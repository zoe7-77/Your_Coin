use crate::error::{Result, YourCoinError};
use crate::{
    block::{aggregate_block_signatures, BlockHeader},
    bls::{BlsAggSignature, BlsKeypair, BlsSignature},
    ledger::Ledger,
    p2p::{GossipParams, P2PEvent, P2PMessage, P2PNode},
    tx::Tx,
    vrf::{calc_threshold, check_lottery, prove, VrfKeypair},
};
use blst::min_pk::PublicKey;
use futures::StreamExt;
use libp2p::{multiaddr::Multiaddr, request_response, swarm::SwarmEvent};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock};
use tokio::time::{sleep, Duration};

const BLOCK_REWARD: u64 = 100;

// NOTE: When both locks are needed, always acquire the ledger lock before
// obtaining the tx_pool lock.  This global order prevents potential deadlocks
// across threads that access these two structures.

/// Apply transactions to the ledger and tally governance votes.
pub fn apply_transactions(
    ledger: &mut Ledger,
    txs: &[Tx],
    producer_idx: usize,
    votes: &mut HashMap<String, usize>,
) {
    for tx in txs {
        match tx {
            Tx::Transfer(t) => {
                if let Err(e) = tx.verify(ledger) {
                    log::error!("apply_transactions: tx verify failed: {:?}", e);
                    continue;
                }
                match ledger.transfer(t.from, t.to, t.amt) {
                    Ok(()) => {
                        ledger.nonces[t.from].fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    Err(e) => {
                        log::error!("apply_transactions: transfer failed: {:?}", e);
                    }
                }
            }
            Tx::Gov(g) => {
                let count = votes.entry(g.cmd.clone()).or_insert(0);
                *count += 1;
                let threshold = (ledger.balances.len() * 2) / 3;
                if *count >= threshold.max(1) {
                    let _ = ledger.config.apply_command(&g.cmd);
                    *count = 0;
                }
            }
        }
    }
    if !txs.is_empty() && ledger.balances[Ledger::GENESIS_INDEX] >= BLOCK_REWARD {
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
    let mut votes: HashMap<String, usize> = HashMap::new();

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
                if let Some(_) = ev {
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
                        if led.stakes.get(producer_idx).copied().unwrap_or(0) > 0 {
                            led.stakes[producer_idx] -= 1;
                        }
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
                    proposer: 0,
                    vrf_proof: pf.proof.clone(),
                    agg_sig: vec![],
                    signers: vec![0],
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

/// 多节点VRF+BLS共识的简化实现。节点通过广播VRF结果选出每轮出块者，
/// 其它节点对区块头签名并返回，由提议者聚合后再广播。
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
    let addr: Multiaddr = match format!("/ip4/0.0.0.0/tcp/{}", listen_port).parse() {
        Ok(a) => a,
        Err(e) => return Err(YourCoinError::NetworkError(e.to_string())),
    };
    let mut node = P2PNode::new(addr, false, gossip).await?;
    for p in &peers {
        let _ = node.dial(p.clone());
    }

    let mut round: u64 = 0;
    let mut epoch_start = 0u64;
    let mut wins: HashMap<usize, usize> = HashMap::new();
    let mut votes: HashMap<String, usize> = HashMap::new();
    loop {
        let block_time = match ledger.read() {
            Ok(l) => l.config.block_time_secs,
            Err(_) => {
                log::error!("ledger lock poisoned");
                1
            }
        };
        round += 1;
        {
            if let Ok(mut led) = ledger.write() {
                led.set_current_round(round);
                let _ = led.lazy_recycle_accounts_dynamic();
            } else {
                log::error!("round {round}: failed to acquire ledger write lock");
            }
        }
        {
            let led = match ledger.read() {
                Ok(l) => l,
                Err(_) => {
                    log::error!("ledger lock poisoned");
                    continue;
                }
            };
            if led.stakes.get(node_idx).copied().unwrap_or(0) == 0 {
                continue;
            }
            if round - epoch_start >= 100 {
                wins.clear();
                epoch_start = round;
            }
            if wins.get(&node_idx).copied().unwrap_or(0) >= led.config.vrf_win_limit {
                continue;
            }
        }
        // 广播VRF proof
        let pf = match prove(&vrf_key, &round.to_le_bytes()) {
            Ok(p) => p,
            Err(e) => {
                log::error!("vrf prove failed: {e:?}");
                continue;
            }
        };
        let msg = match bincode::serialize(&(node_idx as u64, round, pf.proof.clone())) {
            Ok(b) => b,
            Err(e) => {
                log::error!("serialize vrf msg failed: {e}");
                continue;
            }
        };
        node.broadcast(P2PMessage::VrfProof(msg.clone()));

        // 收集他人proof，简单等待一个区块时间
        let mut proofs: Vec<(usize, Vec<u8>)> = vec![(node_idx, pf.output.clone())];
        let wait = sleep(Duration::from_millis(block_time * 500));
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => break,
                ev = node.swarm.next() => {
                    if let Some(SwarmEvent::Behaviour(P2PEvent::RequestResponse(request_response::Event::Message { peer: _, message }))) = ev {
                        if let request_response::Message::Request { request, .. } = message {
                            if let P2PMessage::VrfProof(data) = request {
                                if let Ok((idx, r, proof)) = bincode::deserialize::<(u64,u64,Vec<u8>)>(&data) {
                                    if r == round { proofs.push((idx as usize, proof)); }
                                }
                            }
                        }
                    }
                }
            }
        }
        // 简单按节点索引决定提议者，若收不到则自己出块
        let proposer = proofs
            .iter()
            .min_by_key(|p| &p.1)
            .map(|p| p.0)
            .unwrap_or(node_idx);
        if proposer != node_idx {
            continue;
        }
        wins.entry(node_idx).and_modify(|c| *c += 1).or_insert(1);
        {
            if let Ok(mut led) = ledger.write() {
                if led.stakes.get(node_idx).copied().unwrap_or(0) > 0 {
                    led.stakes[node_idx] -= 1;
                }
            } else {
                log::error!("round {round}: failed to acquire ledger write lock");
            }
        }

        // 组块
        let mut txs = vec![];
        {
            let mut ledger_guard = match ledger.write() {
                Ok(l) => l,
                Err(_) => {
                    log::error!("round {round}: failed to acquire ledger write lock");
                    continue;
                }
            };
            if let Ok(mut pool) = tx_pool.lock() {
                txs.extend(pool.drain(..));
            } else {
                log::error!("tx_pool lock poisoned");
                continue;
            }
            if txs.is_empty() {
                continue;
            }
            apply_transactions(&mut ledger_guard, &txs, node_idx, &mut votes);
        }
        let header = BlockHeader {
            round,
            proposer: node_idx,
            vrf_proof: pf.proof.clone(),
            agg_sig: vec![],
            signers: vec![node_idx],
        };
        let bytes = match bincode::serialize(&header) {
            Ok(b) => b,
            Err(e) => {
                log::error!("serialize header failed: {e}");
                continue;
            }
        };
        let sig = BlsSignature::sign(&bls_key.secret, &bytes, crate::bls::DST_BLOCK_SIG);
        let sig_msg = match bincode::serialize(&(round, node_idx as u64, sig.to_bytes().to_vec())) {
            Ok(b) => b,
            Err(e) => {
                log::error!("serialize sig msg failed: {e}");
                continue;
            }
        };
        node.broadcast(P2PMessage::NewBlock(bytes.clone()));
        node.broadcast(P2PMessage::AggSig(sig_msg.clone()));

        // 收集签名
        let mut sigs: Vec<(usize, BlsSignature)> = vec![(node_idx, sig.clone())];
        let wait = sleep(Duration::from_millis(block_time * 500));
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => break,
                ev = node.swarm.next() => {
                    if let Some(SwarmEvent::Behaviour(P2PEvent::RequestResponse(request_response::Event::Message { peer: _, message }))) = ev {
                        if let request_response::Message::Request { request, .. } = message {
                            match request {
                                P2PMessage::AggSig(data) => {
                                    if let Ok((r, idx, sig_bytes)) = bincode::deserialize::<(u64,u64,Vec<u8>)>(&data) {
                                        if r == round && (idx as usize) < total_nodes {
                                            if let Some(sig) = crate::bls::BlsSignature::from_bytes(&sig_bytes) {
                                                let pk = &all_pks[idx as usize];
                                                if sig.verify(pk, &bytes, crate::bls::DST_BLOCK_SIG) {
                                                    sigs.push((idx as usize, sig));
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        let sig_vec: Vec<BlsSignature> = sigs.iter().map(|(_, s)| s.clone()).collect();
        let agg = match BlsAggSignature::aggregate(&sig_vec) {
            Some(a) => a,
            None => {
                log::error!("aggregate sig failed");
                continue;
            }
        };
        let signer_pks: Vec<_> = sigs.iter().map(|(i, _)| all_pks[*i]).collect();
        if !agg.verify(&signer_pks, &bytes, crate::bls::DST_BLOCK_SIG) {
            continue;
        }
        let mut final_hdr = header.clone();
        final_hdr.agg_sig = agg.to_bytes().to_vec();
        final_hdr.signers = sigs.iter().map(|(i, _)| *i).collect();
        let out = match bincode::serialize(&final_hdr) {
            Ok(b) => b,
            Err(e) => {
                log::error!("serialize block failed: {e}");
                continue;
            }
        };
        node.broadcast(P2PMessage::NewBlock(out));
        if let Some(m) = &metrics {
            m.blocks.inc();
            m.txs.inc_by(txs.len() as u64);
        }
    }
}
