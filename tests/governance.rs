use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use std::collections::HashMap;
use tempfile::NamedTempFile;
use your_coin::{
    apply_transactions,
    bls::BlsKeypair,
    tx::{GovProposal, Tx},
    Config, Ledger,
};

#[allow(clippy::field_reassign_with_default)]
fn gen_temp_config() -> (Config, NamedTempFile) {
    let mut tmp = NamedTempFile::new().unwrap();
    let rng = &mut thread_rng();
    let degree: usize = 8;
    let pp = KZG10::<Bls12_381, DensePolynomial<_>>::setup(degree, false, rng).unwrap();
    let powers_of_g = pp.powers_of_g[..=degree].to_vec();
    let powers_of_gamma_g = (0..=degree).map(|i| pp.powers_of_gamma_g[&i]).collect();
    let powers: Powers<Bls12_381> = Powers {
        powers_of_g: Cow::Owned(powers_of_g),
        powers_of_gamma_g: Cow::Owned(powers_of_gamma_g),
    };
    let vk: VerifierKey<Bls12_381> = VerifierKey {
        g: pp.powers_of_g[0],
        gamma_g: pp.powers_of_gamma_g[&0],
        h: pp.h,
        beta_h: pp.beta_h,
        prepared_h: pp.prepared_h.clone(),
        prepared_beta_h: pp.prepared_beta_h.clone(),
    };
    powers.serialize_uncompressed(&mut tmp).unwrap();
    vk.serialize_uncompressed(&mut tmp).unwrap();
    let mut cfg = Config::default();
    cfg.kzg_params_path = tmp.path().to_string_lossy().into();
    cfg.kzg_params_hash = String::new();
    (cfg, tmp)
}

#[test]
fn test_governance_updates_config() {
    let (mut cfg, _tmp) = gen_temp_config();
    let kp = BlsKeypair::generate().unwrap();
    cfg.initial_balances = vec![(hex::encode(kp.public_bytes()), 1000)];
    let mut ledger = Ledger::new(vec![1000u64], &cfg).unwrap();
    let cmd = "set_min_fee 10".to_string();
    let tx1 = Tx::Gov(GovProposal::new(cfg.genesis_id(), 0, cmd.clone(), &kp));
    let mut votes = HashMap::new();
    apply_transactions(&mut ledger, &[tx1], 0, &mut votes);
    assert_eq!(ledger.config.min_fee, 10);
}

#[test]
fn test_governance_vrf_params() {
    let (mut cfg, _tmp) = gen_temp_config();
    let kp = BlsKeypair::generate().unwrap();
    cfg.initial_balances = vec![(hex::encode(kp.public_bytes()), 1000)];
    let mut ledger = Ledger::new(vec![1000u64], &cfg).unwrap();
    let mut votes = HashMap::new();

    let cmd1 = "set_vrf_threshold 0.25".to_string();
    let tx1 = Tx::Gov(GovProposal::new(cfg.genesis_id(), 0, cmd1.clone(), &kp));
    apply_transactions(&mut ledger, &[tx1], 0, &mut votes);
    assert!((ledger.config.vrf_threshold - 0.25).abs() < f64::EPSILON);

    let cmd2 = "set_vrf_win_limit 5".to_string();
    let t3 = Tx::Gov(GovProposal::for_epoch(
        cfg.genesis_id(),
        0,
        1,
        cmd2.clone(),
        &kp,
    ));
    apply_transactions(&mut ledger, &[t3], 0, &mut votes);
    assert_eq!(ledger.config.vrf_win_limit, 5);
}

#[test]
fn authenticated_quorum_survives_restart_and_rejects_replays() {
    use your_coin::{consensus::apply_batch, Storage};
    let (mut cfg, _tmp) = gen_temp_config();
    let keys: Vec<_> = (0..4).map(|_| BlsKeypair::generate().unwrap()).collect();
    cfg.initial_balances = keys
        .iter()
        .map(|k| (hex::encode(k.public_bytes()), 100))
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::open(dir.path()).unwrap();
    let mut ledger = Ledger::new(vec![100; 4], &cfg).unwrap();
    let vote = |i: usize| {
        Tx::Gov(GovProposal::new(
            cfg.genesis_id(),
            i,
            "set_min_fee 7".into(),
            &keys[i],
        ))
    };
    let forged = Tx::Gov(GovProposal::new(
        cfg.genesis_id(),
        1,
        "set_min_fee 7".into(),
        &keys[0],
    ));
    let bad = Tx::Gov(GovProposal::new(
        cfg.genesis_id(),
        1,
        "set_block_time_secs 0".into(),
        &keys[1],
    ));
    let accepted = apply_batch(&mut ledger, &[vote(0), vote(0), forged, bad, vote(1)]);
    assert_eq!(accepted.len(), 2);
    assert_eq!(ledger.config.min_fee, 0);
    store.save_accounts(&ledger).unwrap();
    let mut ledger = Ledger::new_with_store(vec![], Some(&store), &cfg).unwrap();
    apply_batch(&mut ledger, &[vote(2)]);
    assert_eq!(ledger.config.min_fee, 7);
    store.save_accounts(&ledger).unwrap();
    let mut ledger = Ledger::new_with_store(vec![], Some(&store), &cfg).unwrap();
    assert_eq!(ledger.config.min_fee, 7);
    assert_eq!(ledger.governance.epoch, 1);
    assert!(apply_batch(&mut ledger, &[vote(0), vote(1), vote(2)]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_validators_commit_only_after_both_sign() {
    use futures::StreamExt;
    use libp2p::swarm::SwarmEvent;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex, RwLock};
    use tokio::time::{sleep, timeout, Duration};
    use your_coin::{consensus::run_committee, p2p::P2PNode, vrf::VrfKeypair};
    let (mut cfg, _tmp) = gen_temp_config();
    let keys = [
        BlsKeypair::generate().unwrap(),
        BlsKeypair::generate().unwrap(),
    ];
    cfg.initial_balances = vec![
        (String::new(), 1000),
        (hex::encode(keys[0].public_bytes()), 100),
        (hex::encode(keys[1].public_bytes()), 100),
    ];
    cfg.initial_stakes = vec![(1, 10), (2, 10)];
    cfg.validator_vrf_keys = keys
        .iter()
        .map(|key| hex::encode(&VrfKeypair::for_validator(key).unwrap().pk))
        .collect();
    let ledger = Ledger::new_with_store(vec![1000, 100, 100], None, &cfg).unwrap();
    let ledgers = [
        Arc::new(RwLock::new(ledger.clone())),
        Arc::new(RwLock::new(ledger)),
    ];
    let mut peers = vec![];
    let mut nodes = vec![];
    for _ in 0..2 {
        let mut node =
            P2PNode::ephemeral("/ip4/127.0.0.1/tcp/0".parse().unwrap(), cfg.gossip_params())
                .unwrap();
        loop {
            if let Some(SwarmEvent::NewListenAddr { address, .. }) = node.swarm.next().await {
                peers.push(address);
                break;
            }
        }
        nodes.push(node);
    }
    let txs: VecDeque<_> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| {
            Tx::Gov(GovProposal::new(
                cfg.genesis_id(),
                i + 1,
                "set_min_fee 17".into(),
                k,
            ))
        })
        .collect();
    let pool = Arc::new(Mutex::new(txs));
    let mut tasks = vec![];
    let slots = Arc::new(Mutex::new(Vec::new()));
    for (i, mut node) in nodes.into_iter().enumerate() {
        if i == 1 {
            sleep(Duration::from_secs(3)).await;
            assert_eq!(ledgers[0].read().unwrap().current_round, 0);
            assert_eq!(pool.lock().unwrap().len(), 2);
            node.dial(peers[0].clone()).unwrap();
        }
        let local = ledgers[i].clone();
        let queue = if i == 0 {
            pool.clone()
        } else {
            Default::default()
        };
        let signer = keys[i].clone();
        let committee = [keys[0].public, keys[1].public];
        let history = slots.clone();
        tasks.push(tokio::spawn(async move {
            run_committee(
                node,
                local,
                queue,
                signer.clone(),
                VrfKeypair::for_validator(&signer).unwrap(),
                i + 1,
                &committee,
                None,
                Some(Box::new(move |ledger, _| {
                    if i == 0 {
                        history.lock().unwrap().push(ledger.chain.slot);
                    }
                    Ok(())
                })),
            )
            .await
            .unwrap()
        }));
    }
    timeout(Duration::from_secs(14), async {
        while !ledgers
            .iter()
            .all(|l| l.read().unwrap().config.min_fee == 17)
        {
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();
    for task in tasks {
        task.abort();
    }
    let tip = ledgers[0].read().unwrap().chain.tip;
    for l in ledgers {
        let l = l.read().unwrap();
        assert_eq!(l.config.min_fee, 17);
        assert_eq!(l.chain.tip, tip);
        // Votes can arrive together or in successive blocks. Reconstruct
        // every proposer reward from the slots actually committed.
        let committed = slots.lock().unwrap();
        assert!((1..=2).contains(&committed.len()));
        assert_eq!(l.current_round, committed.len() as u64);
        let mut expected = [1000, 90, 90];
        for slot in committed.iter() {
            let producer = 1 + ((slot / cfg.block_time_secs) % 2) as usize;
            expected[0] -= 100;
            expected[producer] += 100;
        }
        assert_eq!(l.balances, expected);
        assert_eq!(l.stakes, [0, 10, 10]);
    }
    assert!(pool.lock().unwrap().is_empty());
}
