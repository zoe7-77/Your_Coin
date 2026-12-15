use crate::error::{Result, YourCoinError};
use crate::{
    block::{aggregate_block_signatures, BlockHeader},
    bls::{BlsKeypair, BlsSignature},
    ledger::Ledger,
    p2p::{GossipParams, P2PEvent, P2PMessage, P2PNode},
    tx::Tx,
    vrf::{calc_threshold, check_lottery, prove, VrfKeypair},
};
use blst::min_pk::PublicKey;
use futures::StreamExt;
use libp2p::{multiaddr::Multiaddr, swarm::SwarmEvent};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};
use tokio::time::{sleep, Duration};

const BLOCK_REWARD: u64 = 100;

// NOTE: When both locks are needed, always acquire the ledger lock before
// obtaining the tx_pool lock.  This global order prevents potential deadlocks
// across threads that access these two structures.

/// One vote per distinct configured BLS key on each proposed command.
pub fn apply_batch(ledger: &mut Ledger, txs: &[Tx]) -> Vec<Tx> {
    let mut accepted = Vec::new();
    // All transfer witnesses open against the parent. Apply debits sequentially,
    // so duplicate nonces and insufficient funds still fail on the live state.
    let parent = ledger.clone();
    for tx in txs {
        let base = if matches!(tx, Tx::Transfer(_)) {
            &parent
        } else {
            &*ledger
        };
        if tx.verify(base).is_err() {
            continue;
        }
        match tx {
            Tx::Validator(a) => {
                if a.apply(ledger).is_err() {
                    continue;
                }
            }
            Tx::Evidence(e) => {
                if e.apply(ledger).is_err() {
                    continue;
                }
            }
            Tx::Register(r) => {
                if ledger.register_owner(&r.public_key).is_err() {
                    continue;
                }
            }
            Tx::Transfer(t) => {
                if ledger.nonces[t.from].load(std::sync::atomic::Ordering::SeqCst) != t.nonce
                    || ledger.pay(t.from, t.to, t.amt, t.fee).is_err()
                {
                    continue;
                }
                ledger.nonces[t.from].fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Tx::Gov(g) => {
                let Some(key) = ledger.account_pubkey_bytes(g.proposer) else {
                    continue;
                };
                let electorate = (0..ledger
                    .config
                    .initial_balances
                    .len()
                    .min(ledger.balances.len()))
                    .filter_map(|i| ledger.account_pubkey_bytes(i))
                    .filter_map(|pk| PublicKey::key_validate(&pk).ok())
                    .map(|pk| pk.to_bytes())
                    .collect::<std::collections::HashSet<_>>();
                let Ok(pk) = PublicKey::key_validate(&key) else {
                    continue;
                };
                let voters = ledger.governance.pending.entry(g.cmd.clone()).or_default();
                if !voters.insert(pk.to_bytes().to_vec()) {
                    continue;
                }
                if voters.len() >= (2 * electorate.len()).div_ceil(3) {
                    if let Ok(Some(i)) = crate::validators::admission(&g.cmd, ledger) {
                        ledger.chain.registry.admitted.insert(i);
                    } else {
                        if ledger.config.apply_command(&g.cmd).is_err() {
                            continue;
                        }

                        let name = g.cmd.split_whitespace().next().unwrap();
                        ledger
                            .governance
                            .commands
                            .insert(name.into(), g.cmd.clone());
                    }
                    ledger.governance.epoch += 1;
                    ledger.governance.pending.clear();
                }
            }
        }
        accepted.push(tx.clone());
    }
    accepted
}

pub fn apply_transactions(
    ledger: &mut Ledger,
    txs: &[Tx],
    producer_idx: usize,
    votes: &mut HashMap<String, usize>,
) {
    let accepted = apply_batch(ledger, txs);
    // Preserve the original public count API. Only the signed ledger state controls quorum.
    *votes = ledger
        .governance
        .pending
        .iter()
        .map(|(cmd, keys)| (cmd.clone(), keys.len()))
        .collect();
    if !accepted.is_empty() && ledger.balances[Ledger::GENESIS_INDEX] >= BLOCK_REWARD {
        if let Err(e) = ledger.transfer_from_genesis(producer_idx, BLOCK_REWARD) {
            log::error!("block reward failed: {:?}", e);
        }
    }
}

/// 简化版共识循环：单节点根据VRF决定是否出块，出块后广播BLS签名的区块头。
pub async fn run_single_node(
    listen_port: u16,
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    bls_key: BlsKeypair,
    vrf_key: VrfKeypair,
    producer_idx: usize,
    metrics: Option<crate::monitor::Metrics>,
) -> Result<()> {
    let addr: Multiaddr = match format!("/ip4/0.0.0.0/tcp/{}", listen_port).parse() {
        Ok(a) => a,
        Err(e) => return Err(YourCoinError::NetworkError(e.to_string())),
    };
    let mut node = P2PNode::new(addr, true, GossipParams::default()).await?;

    let mut round: u64 = 0;
    let mut epoch_start = 0u64;
    let mut wins: HashMap<usize, usize> = HashMap::new();
    let mut last_inflation = 0u64;
    let mut votes = HashMap::new();

    loop {
        let block_time = match ledger.read() {
            Ok(l) => l.config.block_time_secs,
            Err(_) => {
                log::error!("ledger lock poisoned");
                1
            }
        };
        let rounds_per_year = 31_536_000 / block_time.max(1);
        tokio::select! {
            ev = node.swarm.next() => {
                if ev.is_some() {
                    // ignore events, connections logged inside p2p module
                }
            }
            _ = sleep(Duration::from_secs(block_time)) => {
                round += 1;
                {
                    if let Ok(mut led) = ledger.write() {
                        led.set_current_round(round);
                        let _ = led.lazy_recycle_accounts_dynamic();
                    } else {
                        log::error!("round {round}: failed to acquire ledger write lock");
                    }
                }
                let thr = match ledger.read() {
                    Ok(led) => calc_threshold(led.config.vrf_threshold),
                    Err(_) => {
                        log::error!("ledger lock poisoned");
                        continue;
                    }
                };
                {
                    let led = match ledger.read() {
                        Ok(l) => l,
                        Err(_) => {
                            log::error!("ledger lock poisoned");
                            continue;
                        }
                    };
                    if led.stakes.get(producer_idx).copied().unwrap_or(0) == 0 {
                        continue;
                    }
                    if round - epoch_start >= 100 {
                        wins.clear();
                        epoch_start = round;
                    }
                    if wins.get(&producer_idx).copied().unwrap_or(0) >= led.config.vrf_win_limit {
                        continue;
                    }
                }
                let pf = match prove(&vrf_key, &round.to_le_bytes()) {
                    Ok(p) => p,
                    Err(e) => {
                        log::error!("vrf prove failed: {e:?}");
                        continue;
                    }
                };
                if !check_lottery(&pf.output, thr) { continue; }
                wins.entry(producer_idx).and_modify(|c| *c +=1).or_insert(1);
                {
                    if let Ok(mut led) = ledger.write() {
                        if round - last_inflation >= rounds_per_year {
                            let recipients: Vec<usize> = led
                                .stakes
                                .iter()
                                .enumerate()
                                .filter_map(|(i, &s)| if s > 0 { Some(i) } else { None })
                                .collect();
                            let _ = led.apply_annual_inflation(&recipients);
                            last_inflation = round;
                        }
                    } else {
                        log::error!("round {round}: failed to acquire ledger write lock");
                    }
                }

                let mut ledger_guard = match ledger.write() {
                    Ok(l) => l,
                    Err(_) => {
                        log::error!("round {round}: failed to acquire ledger write lock");
                        continue;
                    }
                };
                let mut txs = vec![];
                {
                    if let Ok(mut pool) = tx_pool.lock() {
                        txs.extend(pool.drain(..));
                    } else {
                        log::error!("tx_pool lock poisoned");
                        continue;
                    }
                }
                if txs.is_empty() { continue; }
                apply_transactions(&mut ledger_guard, &txs, producer_idx, &mut votes);
                let header = BlockHeader {
                    round,
                    proposer: producer_idx,
                    vrf_proof: pf.proof.clone(),
                    agg_sig: vec![],
                    signers: vec![producer_idx],
                };
                let bytes = match bincode::serialize(&header) {
                    Ok(b) => b,
                    Err(e) => {
                        log::error!("serialize header failed: {e}");
                        continue;
                    }
                };
                let agg = match aggregate_block_signatures(&[bls_key.clone()], &bytes) {
                    Some(a) => a,
                    None => {
                        log::error!("agg sig failed");
                        continue;
                    }
                };
                let mut hdr = header;
                hdr.agg_sig = agg.to_bytes().to_vec();
                let out = match bincode::serialize(&hdr) {
                    Ok(b) => b,
                    Err(e) => {
                        log::error!("serialize hdr failed: {e}");
                        continue;
                    }
                };
                node.broadcast(P2PMessage::NewBlock(out));
                if let Some(m) = &metrics { m.blocks.inc(); m.txs.inc_by(txs.len() as u64); }
                log::info!("[共识] round {} produced block with {} txs", round, txs.len());
            }
        }
    }
}

mod finality;
pub use finality::run_persistent_committee;
pub type CommitHook = Box<dyn Fn(&Ledger, &[Tx]) -> Result<()> + Send + Sync>;

#[allow(clippy::too_many_arguments)]
pub async fn run_multi_node(
    listen_port: u16,
    peers: Vec<Multiaddr>,
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    bls_key: BlsKeypair,
    vrf_key: VrfKeypair,
    node_idx: usize,
    total_nodes: usize,
    all_pks: &[PublicKey],
    gossip: GossipParams,
    metrics: Option<crate::monitor::Metrics>,
) -> Result<()> {
    if total_nodes != all_pks.len() {
        return Err(YourCoinError::InvalidAccount);
    }
    let addr = format!("/ip4/0.0.0.0/tcp/{listen_port}")
        .parse()
        .map_err(|_| YourCoinError::NetworkError("invalid listen address".into()))?;
    let mut node = P2PNode::new(addr, false, gossip).await?;
    for peer in peers {
        node.dial(peer)?;
    }
    run_committee(
        node, ledger, tx_pool, bls_key, vrf_key, node_idx, all_pks, metrics, None,
    )
    .await
}

/// Each configured staked key has one committee slot. Account indices may be sparse.
#[allow(clippy::too_many_arguments)]
pub async fn run_committee(
    node: P2PNode,
    ledger: Arc<RwLock<Ledger>>,
    pool: Arc<Mutex<VecDeque<Tx>>>,
    key: BlsKeypair,
    vrf: VrfKeypair,
    account: usize,
    keys: &[PublicKey],
    metrics: Option<crate::monitor::Metrics>,
    persist: Option<CommitHook>,
) -> Result<()> {
    run_persistent_committee(
        node, ledger, pool, key, vrf, account, keys, metrics, persist, None,
    )
    .await
}
pub(crate) use finality::check_tip;
