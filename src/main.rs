use ark_serialize::CanonicalSerialize;
use hex;
use libp2p::kad::RecordKey;
use libp2p::multiaddr::Multiaddr;
use log::{error, info, warn};
use your_coin::bls::BlsKeypair;
use your_coin::config::Config;
use your_coin::consensus::run_multi_node;
use your_coin::error::Result;
use your_coin::ledger::Ledger;
use your_coin::monitor::{self, Metrics};
use your_coin::run_wallet_gui;
use your_coin::simple_archive::SimpleArchive;
use your_coin::storage::Storage;
use your_coin::tx::Tx;
use your_coin::vrf::VrfKeypair;
use your_coin::witness::Witness;
use your_coin::witness_cache::WitnessCache;
use your_coin::RegistrationTracker;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    // 1. 加载配置
    let config = Config::try_load("config.toml");
    std::env::set_var("RUST_LOG", &config.log_level);
    env_logger::init();
    info!("[节点启动] 配置: {:?}", config);

    let registry = prometheus::Registry::new();
    let metrics = Metrics::new(&registry)?;
    let metrics_port = config.metrics_port;

    tokio::spawn(monitor::start_server(metrics_port, registry));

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

    // 3. 创建 BLS 密钥传递通道，由 GUI 输入后发送
    let (kp_tx, kp_rx) = tokio::sync::oneshot::channel::<BlsKeypair>();

    // 4. 启动内置 DHT 归档节点
    let listen: Multiaddr = config.archive_listen.parse().expect("bad multiaddr");
    let peers: Vec<Multiaddr> = config
        .archive_boot_nodes
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect();
    let (archive_task, archive_handle) = SimpleArchive::new(listen, peers);
    tokio::spawn(archive_task.run());

    // 5. 启动交易池（内存简易版）
    let tx_pool = Arc::new(Mutex::new(VecDeque::<Tx>::new()));

    // 5.1 启动 RPC 服务，提供外部接口
    let rpc_ledger = Arc::clone(&ledger);
    let rpc_pool = Arc::clone(&tx_pool);
    let rpc_port = config.rpc_port;
    let rpc_key = config.rpc_api_key.clone();
    tokio::spawn(your_coin::start_rpc_server(
        rpc_port,
        rpc_key,
        rpc_ledger,
        rpc_pool,
        Arc::clone(&registration),
        storage.clone(),
    ));

    // 5.5 启动简化共识线程（VRF+BLS+P2P）
    let ledger_cons = Arc::clone(&ledger);
    let pool_cons = Arc::clone(&tx_pool);
    let vrf_key = match VrfKeypair::generate() {
        Ok(k) => k,
        Err(e) => {
            error!("[vrf] key generation failed: {e:?}");
            return Err(e);
        }
    };
    let port = config.p2p_port;
    let metrics_clone = metrics.clone();
    let config_cons = config.clone();
    tokio::spawn(async move {
        match kp_rx.await {
            Ok(bls_cons) => {
                let peers: Vec<Multiaddr> = config_cons
                    .boot_nodes
                    .iter()
                    .filter_map(|a| a.parse().ok())
                    .collect();
                let all_pks: Vec<_> = config_cons
                    .initial_balances
                    .iter()
                    .filter_map(|(addr, _)| hex::decode(addr).ok())
                    .filter_map(|b| your_coin::bls::BlsKeypair::public_from_bytes(&b))
                    .collect();
                let node_idx =
                    find_index_by_pubkey(&config_cons, &bls_cons.public_bytes()).unwrap_or(0);
                let total_nodes = all_pks.len();
                let _ = run_multi_node(
                    port,
                    peers,
                    ledger_cons,
                    pool_cons,
                    bls_cons,
                    vrf_key,
                    node_idx,
                    total_nodes,
                    &all_pks,
                    config_cons.gossip_params(),
                    Some(metrics_clone),
                )
                .await;
            }
            Err(_) => error!("[consensus] key channel closed"),
        }
    });

    // 6. 启动后台区块生产线程
    let ledger2 = Arc::clone(&ledger);
    let tx_pool2 = Arc::clone(&tx_pool);
    let storage2 = storage.clone();
    let config2 = config.clone(); // 注意：Config 需实现 Clone

    tokio::spawn(async move {
        let mut round_counter = 0u64;
        loop {
            tokio::time::sleep(Duration::from_secs(config2.block_time_secs)).await;
            round_counter += 1;

            // 收集当前交易池
            let txs: Vec<_> = {
                let mut pool = match tx_pool2.lock() {
                    Ok(p) => p,
                    Err(_) => {
                        error!("tx_pool lock poisoned");
                        continue;
                    }
                };
                let txs: Vec<_> = pool.drain(..).collect();
                txs
            };

            if txs.is_empty() {
                info!("[区块生产] 暂无新交易");
                continue;
            }

            {
                // 先锁账本再处理交易
                let mut ledger = match ledger2.write() {
                    Ok(l) => l,
                    Err(_) => {
                        error!("[区块生产] ledger write lock poisoned");
                        continue;
                    }
                };
                ledger.set_current_round(round_counter);
                let _ = ledger.lazy_recycle_accounts_dynamic();

                // 执行所有交易（必须先验证签名与见证）
                use std::sync::atomic::Ordering;
                for tx in &txs {
                    if let Tx::Transfer(t) = tx {
                        if let Err(e) = tx.verify(&ledger) {
                            warn!("[区块生产] tx verify failed: {e:?}");
                            continue;
                        }
                        if let Err(e) = ledger.transfer(t.from, t.to, t.amt) {
                            error!("[区块生产] 转账失败: {e:?}");
                        } else {
                            ledger.nonces[t.from].fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }

                info!("[区块生产] 新账本根: {:?}", ledger.commitment);
                if let Err(e) = storage2.save_balances(&ledger.balances) {
                    error!("[存储] 保存余额失败: {e:?}");
                }
                let nonce_vals: Vec<u64> = ledger
                    .nonces
                    .iter()
                    .map(|n| n.load(std::sync::atomic::Ordering::SeqCst))
                    .collect();
                if let Err(e) = storage2.save_nonces(&nonce_vals) {
                    error!("[存储] 保存nonce失败: {e:?}");
                }
                let mut cbytes = Vec::new();
                if let Err(e) = ledger.commitment.serialize_uncompressed(&mut cbytes) {
                    error!("[存储] commitment serialize error: {e:?}");
                }
                if let Err(e) = storage2.append_commitment(&cbytes) {
                    error!("[存储] 追加commitment失败: {e:?}");
                }
            }

            // 打包区块正文并存入DHT
            let tx_bytes = match bincode::serialize(&txs) {
                Ok(b) => b,
                Err(e) => {
                    error!("[区块生产] serialize txs failed: {e:?}");
                    continue;
                }
            };
            let key_hash = match your_coin::utils::blake2b32(&tx_bytes) {
                Ok(h) => h,
                Err(e) => {
                    error!("[归档] hash failed: {e:?}");
                    continue;
                }
            };
            let record_key = RecordKey::new(&key_hash);
            if let Err(e) = archive_handle
                .put(record_key.clone(), tx_bytes.clone())
                .await
            {
                error!("[归档] 上传失败: {e:?}");
                continue;
            }
            info!(
                "[区块生产] 区块正文已归档为 {:?}",
                hex::encode(record_key.to_vec())
            );
            if let Err(e) = storage2.append_txs(&tx_bytes) {
                error!("[存储] 追加交易失败: {e:?}");
            }
            let cid_hex = hex::encode(record_key.to_vec());
            if let Err(e) = storage2.append_cid(&cid_hex) {
                error!("[存储] 追加CID失败: {e:?}");
            }
            let backup_dir = std::path::Path::new(&config2.data_dir).join("backup");
            if let Err(e) = storage2.backup_to(&backup_dir) {
                error!("[存储] 备份失败: {e:?}");
            }
        }
    });

    // 7. 图形界面钱包（egui）
    run_wallet_gui(ledger, tx_pool, Arc::new(config), kp_tx)?;

    Ok(())
}

/// 钱包命令行演示（单节点版）
#[allow(dead_code)]
fn wallet_cli(
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    keypair: BlsKeypair,
    config: Config,
) -> Result<()> {
    use std::io::{stdin, stdout, Write};
    let mut cache = WitnessCache::default();

    loop {
        print!("\n输入命令[balance/transfer/exit]> ");
        stdout().flush().unwrap();

        let mut input = String::new();
        stdin().read_line(&mut input).unwrap();
        let args: Vec<_> = input.split_whitespace().collect();
        if args.is_empty() {
            continue;
        }
        match args[0] {
            "balance" => {
                let pk_bytes = keypair.public_bytes();
                let my_idx = match find_index_by_pubkey(&config, &pk_bytes) {
                    Some(idx) => idx,
                    None => {
                        warn!("[余额] 当前公钥不在初始账户列表中");
                        continue;
                    }
                };
                let bal = {
                    match ledger.read() {
                        Ok(l) => l.balances[my_idx],
                        Err(_) => {
                            error!("ledger lock poisoned");
                            0
                        }
                    }
                };
                info!("[余额] 账户{} 余额: {}", my_idx, bal);
            }
            "transfer" if args.len() == 3 => {
                let to: usize = args[1].parse().unwrap_or(0);
                let amt: u64 = args[2].parse().unwrap_or(0);
                let from_idx = match find_index_by_pubkey(&config, &keypair.public_bytes()) {
                    Some(idx) => idx,
                    None => {
                        warn!("[转账失败] 当前公钥不在初始账户列表中");
                        continue;
                    }
                };

                // 重点：所有 ledger 操作都在大括号内做完
                let (enough_balance, nonce, pi_in, out_from, out_to) = {
                    let ledger = match ledger.read() {
                        Ok(l) => l,
                        Err(_) => {
                            error!("ledger lock poisoned");
                            continue;
                        }
                    };
                    if ledger.balances[from_idx] < amt {
                        (
                            false,
                            0,
                            vec![],
                            Witness {
                                proof: vec![],
                                account_idx: 0,
                            },
                            Witness {
                                proof: vec![],
                                account_idx: 0,
                            },
                        )
                    } else {
                        let nonce =
                            ledger.nonces[from_idx].load(std::sync::atomic::Ordering::SeqCst);
                        // from 账户在当前账本下的旧见证，若已过期自动刷新
                        let pi_in = cache.get(&ledger, from_idx)?.to_bytes()?;

                        // 克隆账本并应用本次转账，生成更新后账本的见证
                        let mut tmp_ledger = ledger.clone();
                        let new_from = tmp_ledger.balances[from_idx] - amt;
                        let new_to = if to < tmp_ledger.balances.len() {
                            tmp_ledger.balances[to] + amt
                        } else {
                            amt
                        };
                        tmp_ledger.batch_update(&[from_idx, to], &[new_from, new_to])?;
                        let out_from =
                            Witness::from_proof(&tmp_ledger.gen_witness(from_idx)?, from_idx)?;
                        let out_to = Witness::from_proof(&tmp_ledger.gen_witness(to)?, to)?;

                        (true, nonce, pi_in, out_from, out_to)
                    }
                };
                if !enough_balance {
                    warn!("[转账失败] 余额不足！");
                    continue;
                }
                let tx = Tx::new(from_idx, to, amt, nonce, pi_in, out_from, out_to, &keypair)?;
                if let Ok(mut pool) = tx_pool.lock() {
                    pool.push_back(tx);
                } else {
                    error!("tx_pool lock poisoned");
                }
                info!("[转账] 已加入交易池，待下轮区块打包。");
            }
            "exit" => break,
            _ => info!("未知命令！用 balance、transfer <to_idx> <amt> 或 exit"),
        }
    }
    Ok(())
}

// 辅助：通过公钥查找在 initial_balances 里的 index
#[allow(dead_code)]
fn find_index_by_pubkey(config: &Config, pk_bytes: &[u8]) -> Option<usize> {
    config
        .initial_balances
        .iter()
        .position(|(addr, _)| match hex::decode(addr) {
            Ok(bytes) => bytes == pk_bytes,
            Err(_) => false,
        })
}
