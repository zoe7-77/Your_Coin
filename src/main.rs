use ark_serialize::CanonicalSerialize;
use libp2p::kad::RecordKey;
use libp2p::multiaddr::Multiaddr;
use log::{error, info, warn};
use your_coin::bls::BlsKeypair;
use your_coin::config::Config;
use your_coin::consensus::{apply_batch, run_persistent_committee, CommitHook};
use your_coin::error::Result;
use your_coin::ledger::Ledger;
use your_coin::monitor::{self, Metrics};
use your_coin::p2p::P2PNode;
use your_coin::run_wallet_gui;
use your_coin::simple_archive::SimpleArchive;
use your_coin::storage::Storage;
use your_coin::tx::Tx;
use your_coin::vrf::VrfKeypair;
use your_coin::RegistrationTracker;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    // 1. 加载配置
    let mut args = std::env::args_os().skip(1);
    let mut validator = None;
    let headless = match args.next() {
        Some(arg)
            if (arg == "--validator-public" || arg == "--validator-stdin")
                && args.next().is_none() =>
        {
            use std::io::IsTerminal;
            if std::io::stdin().is_terminal() {
                return Err(your_coin::error::YourCoinError::ConfigError(
                    "pipe a hex key via protected stdin".into(),
                ));
            }
            let mut line = zeroize::Zeroizing::new(String::new());
            std::io::stdin().read_line(&mut line)?;
            let mut raw = zeroize::Zeroizing::new([0u8; 32]);
            hex::decode_to_slice(line.trim(), raw.as_mut())
                .map_err(|_| your_coin::error::YourCoinError::InvalidAccount)?;
            let key = BlsKeypair::from_bytes(&*raw)?;
            if arg == "--validator-public" {
                println!(
                    "BLS {}\nVRF {}",
                    hex::encode(key.public_bytes()),
                    hex::encode(&VrfKeypair::for_validator(&key)?.pk)
                );
                return Ok(());
            }
            validator = Some(key);
            true
        }
        Some(arg) if arg == "--validator-wallet" => {
            use std::io::IsTerminal;
            let path = args
                .next()
                .ok_or(your_coin::error::YourCoinError::InvalidAccount)?;
            if args.next().is_some() || std::io::stdin().is_terminal() {
                return Err(your_coin::error::YourCoinError::InvalidAccount);
            }
            let mut password = zeroize::Zeroizing::new(String::new());
            std::io::stdin().read_line(&mut password)?;
            validator = Some(BlsKeypair::load_from_encrypted_file(
                path,
                password.trim_end_matches(['\r', '\n']),
            )?);
            true
        }
        None => false,
        Some(arg) if arg == "--headless" && args.next().is_none() => true,
        _ => {
            return Err(your_coin::error::YourCoinError::ConfigError(
                "Usage: your_coin_bin [--headless | --validator-stdin | --validator-wallet KEY | --validator-public]".into(),
            ))
        }
    };
    let config = Config::load("config.toml")?;
    config.validate_genesis()?;
    if headless && validator.is_none() && !config.initial_stakes.is_empty()
        || config.initial_stakes.is_empty()
            && (!config.boot_nodes.is_empty() || validator.is_some())
    {
        return Err(your_coin::error::YourCoinError::ConfigError(
            "validator mode requires initial_stakes and a desktop signer or --validator-stdin"
                .into(),
        ));
    }
    std::env::set_var("RUST_LOG", &config.log_level);
    env_logger::init();
    info!(
        "[节点启动] RPC 端口 {}，监控端口 {}",
        config.rpc_port, config.metrics_port
    );

    let registry = prometheus::Registry::new();
    let metrics = Metrics::new(&registry)?;
    let metrics_port = config.metrics_port;

    let metrics_task = tokio::spawn(monitor::start_server(metrics_port, registry));

    // 打开本地存储
    let storage = Storage::open(&config.data_dir)?;
    let registration = Arc::new(RegistrationTracker::load_from_storage(&storage)?);

    // 2. 初始化账本（创世），若数据库已有则加载
    let initial_balances: Vec<u64> = config
        .initial_balances
        .iter()
        .map(|(_, amt)| *amt)
        .collect();
    let ledger = Arc::new(RwLock::new(Ledger::new_with_store(
        initial_balances,
        Some(&storage),
        &config,
    )?));
    if let Ok(l) = ledger.read() {
        info!("[账本承诺根] {:?}", l.commitment);
    } else {
        error!("[账本承诺根] ledger lock poisoned");
    }

    // 启动内置 DHT 归档节点
    let listen: Multiaddr = config.archive_listen.parse().map_err(|_| {
        your_coin::error::YourCoinError::ConfigError("invalid archive_listen".into())
    })?;
    let peers: Vec<Multiaddr> = config
        .archive_boot_nodes
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect();
    let (archive_task, archive_handle) = SimpleArchive::new(listen, peers);
    tokio::spawn(archive_task.run());

    // 启动交易池（内存简易版）
    let tx_pool = Arc::new(Mutex::new(VecDeque::<Tx>::new()));

    let backup_dir = std::path::Path::new(&config.data_dir).join("backup-v5");
    if let Err(e) = storage.enable_backup(backup_dir) {
        error!("automatic backup unavailable: {e}");
    }
    // 5.1 启动 RPC 服务，提供外部接口
    let rpc_ledger = Arc::clone(&ledger);
    let rpc_pool = Arc::clone(&tx_pool);
    let rpc_port = config.rpc_port;
    let rpc_key = config.rpc_api_key.clone();
    let rpc_task = tokio::spawn(your_coin::start_rpc_server(
        rpc_port,
        rpc_key,
        rpc_ledger,
        rpc_pool,
        Arc::clone(&registration),
        storage.clone(),
    ));

    // Persistence is synchronous with commit. Network archiving never owns the transaction pool.
    let (archive_tx, mut archive_rx) = tokio::sync::mpsc::channel::<(RecordKey, Vec<u8>)>(32);
    tokio::spawn(async move {
        while let Some((key, body)) = archive_rx.recv().await {
            if let Err(e) = archive_handle.put(key, body).await {
                warn!("DHT archive failed: {e}");
            }
        }
    });

    let history = storage.clone();
    let persist: CommitHook = Box::new(move |next, accepted| {
        let body = bincode::serialize(accepted)
            .map_err(|e| your_coin::error::YourCoinError::SerializeError(e.to_string()))?;
        let hash = your_coin::utils::blake2b32(&body)?;
        let mut root = Vec::new();
        next.commitment
            .serialize_uncompressed(&mut root)
            .map_err(|e| your_coin::error::YourCoinError::SerializeError(e.to_string()))?;
        if next.config.initial_stakes.is_empty() {
            storage.commit(next, accepted, None)?;
        }
        if let Err(e) = storage
            .append_commitment(&root)
            .and_then(|_| storage.append_txs(&body))
            .and_then(|_| storage.append_cid(&hex::encode(hash)))
        {
            error!("local archive failed: {e}");
        }
        if archive_tx.try_send((RecordKey::new(&hash), body)).is_err() {
            warn!("DHT queue full or closed, block retained locally");
        }
        Ok(())
    });

    let (stopped, mut stopped_rx) = tokio::sync::oneshot::channel();
    let signer = if config.initial_stakes.is_empty() {
        let local = ledger.clone();
        let pool = tx_pool.clone();
        tokio::spawn(async move {
            loop {
                let delay = match local.read() {
                    Ok(l) => l.config.block_time_secs,
                    Err(_) => return,
                };
                tokio::time::sleep(Duration::from_secs(delay)).await;
                let Ok(mut live) = local.write() else { return };
                let Ok(mut queue) = pool.lock() else { return };
                if queue.is_empty() {
                    continue;
                }
                let mut next = live.clone();
                next.set_current_round(next.current_round.saturating_add(1));
                let mut size = 8;
                let batch: Vec<_> = queue
                    .iter()
                    .take_while(|tx| {
                        size += bincode::serialized_size(tx).unwrap_or_default() as usize;
                        size <= next.config.max_block_size
                    })
                    .cloned()
                    .collect();
                if batch.is_empty() {
                    queue.pop_front();
                    warn!("transaction exceeds block size");
                    continue;
                }
                let accepted = apply_batch(&mut next, &batch);
                if !accepted.is_empty() {
                    if let Err(e) = persist(&next, &accepted) {
                        error!("commit failed: {e}");
                        continue;
                    }
                    *live = next;
                    metrics.blocks.inc();
                    metrics.txs.inc_by(accepted.len() as u64);
                }
                queue.drain(..batch.len());
                if !accepted.is_empty() {
                    queue.retain_mut(|tx| tx.refresh_pending(&live).is_ok());
                }
            }
        });
        None
    } else {
        let (sender, mut receiver) = tokio::sync::watch::channel::<Option<BlsKeypair>>(None);
        let network = ledger.clone();
        let pool = tx_pool.clone();
        let cfg = config.clone();
        let keys: Vec<_> = cfg
            .initial_stakes
            .iter()
            .map(|&(i, _)| {
                let bytes = hex::decode(&cfg.initial_balances[i].0).expect("validated key");
                BlsKeypair::public_from_bytes(&bytes).expect("validated key")
            })
            .collect();
        let persist = Arc::new(persist);
        tokio::spawn(async move {
            loop {
                let active = receiver.borrow_and_update().clone();
                let Some(key) = active else {
                    if receiver.changed().await.is_err() {
                        break;
                    }
                    continue;
                };
                let save = persist.clone();
                let session = async {
                    let idx = network
                        .read()
                        .map_err(|_| your_coin::error::YourCoinError::InvalidAccount)?
                        .owners()
                        .iter()
                        .position(|p| p.eq_ignore_ascii_case(&hex::encode(key.public_bytes())))
                        .unwrap_or(usize::MAX);
                    let addr = format!("/ip4/0.0.0.0/tcp/{}", cfg.p2p_port)
                        .parse()
                        .expect("valid port");
                    let mut node = P2PNode::new(addr, false, cfg.gossip_params()).await?;
                    for peer in &cfg.boot_nodes {
                        if let Err(e) = node.dial(peer.parse().map_err(|_| {
                            your_coin::error::YourCoinError::ConfigError("bad boot node".into())
                        })?) {
                            warn!("boot peer unavailable, will retry: {e}");
                        }
                    }
                    let vrf = VrfKeypair::for_validator(&key)?;
                    run_persistent_committee(
                        node,
                        network.clone(),
                        pool.clone(),
                        key,
                        vrf,
                        idx,
                        &keys,
                        Some(metrics.clone()),
                        Some(Box::new(move |l, t| save(l, t))),
                        Some(history.clone()),
                    )
                    .await
                };
                tokio::select! {
                    biased;
                    changed = receiver.changed() => if changed.is_err() {break;},
                    result = session => {
                        if headless {let _ = stopped.send(result);break;}
                        if let Err(e) = result {error!("validator stopped: {e}");}
                        if receiver.changed().await.is_err() {break;}
                    }
                }
            }
        });
        Some(sender)
    };

    if headless {
        if let (Some(sender), Some(key)) = (&signer, validator) {
            sender.send_replace(Some(key));
        } else {
            info!("[节点启动] 无界面模式，未参与多节点共识");
        }
        return tokio::select! {
            result = &mut stopped_rx, if signer.is_some() => result.unwrap_or_else(|_| Err(
                your_coin::error::YourCoinError::NetworkError("validator task stopped".into())
            )),
            signal = tokio::signal::ctrl_c() => Ok(signal?),
            result = rpc_task => {
                result?;
                Err(your_coin::error::YourCoinError::RpcError("RPC server stopped".into()))
            }
            result = metrics_task => {
                result?;
                Err(your_coin::error::YourCoinError::NetworkError("metrics server stopped".into()))
            }
        };
    }

    // 图形界面钱包（egui）
    run_wallet_gui(ledger, tx_pool, Arc::new(config), signer)?;

    Ok(())
}
