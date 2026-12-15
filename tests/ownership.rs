use std::sync::atomic::Ordering;
use your_coin::{
    consensus::apply_batch,
    tx::{GovProposal, Registration},
    BlsKeypair, Config, Ledger, Storage, Tx, Witness,
};

fn spend(l: &Ledger, key: &BlsKeypair, from: usize, to: usize, amt: u64) -> Tx {
    let input = Witness::from_proof(&l.gen_witness(from).unwrap(), from)
        .unwrap()
        .to_bytes()
        .unwrap();
    let mut next = l.clone();
    next.pay(from, to, amt, l.config.min_fee).unwrap();
    let proof = |i| Witness::from_proof(&next.gen_witness(i).unwrap(), i).unwrap();
    Tx::new(
        l,
        from,
        to,
        amt,
        l.nonces[from].load(Ordering::SeqCst),
        input,
        proof(from),
        proof(to),
        key,
    )
    .unwrap()
}

fn setup(count: usize) -> (Config, Vec<BlsKeypair>) {
    let mut cfg = Config {
        min_fee: 2,
        ..Config::default()
    };
    cfg.initial_balances = vec![("00".repeat(48), 1000)];
    let keys: Vec<_> = (0..count)
        .map(|_| BlsKeypair::generate().unwrap())
        .collect();
    cfg.initial_balances
        .extend(keys.iter().map(|k| (hex::encode(k.public_bytes()), 100)));
    cfg.validate_genesis().unwrap();
    (cfg, keys)
}
fn balances(cfg: &Config) -> Vec<u64> {
    cfg.initial_balances.iter().map(|x| x.1).collect()
}

#[test]
fn common_parent_fees_nonce_and_network_separation() {
    let (cfg, keys) = setup(4);
    let mut l = Ledger::new(balances(&cfg), &cfg).unwrap();
    let a = spend(&l, &keys[0], 1, 2, 12);
    let b = spend(&l, &keys[2], 3, 4, 17);
    let mut other = cfg.clone();
    other.chain_name.push_str("-different");
    let fork = Ledger::new(balances(&other), &other).unwrap();
    assert_eq!(l.commitment, fork.commitment);
    assert!(a.verify(&fork).is_err());
    let vote = Tx::Gov(GovProposal::new(
        l.genesis_id(),
        1,
        "set_min_fee 3".into(),
        &keys[0],
    ));
    assert!(vote.verify(&l).is_ok());
    assert!(vote.verify(&fork).is_err());
    let mut wrong_fee = b.clone();
    if let Tx::Transfer(t) = &mut wrong_fee {
        t.fee = 0;
    }
    assert!(wrong_fee.verify(&l).is_err());
    let mut pool = std::collections::VecDeque::new();
    assert!(a.enqueue(&mut pool));
    assert!(!a.enqueue(&mut pool));
    let accepted = apply_batch(&mut l, &[a.clone(), a, b]);
    assert_eq!(accepted.len(), 2);
    assert_eq!(l.balances, [1004, 86, 112, 81, 117]);
    assert_eq!(l.nonces[1].load(Ordering::SeqCst), 1);
    assert_eq!(l.nonces[3].load(Ordering::SeqCst), 1);
    assert_eq!(
        l.commitment,
        Ledger::new(l.balances.clone(), &cfg).unwrap().commitment
    );
}

#[test]
fn signed_registration_crosses_old_capacity_survives_restart_and_can_spend() {
    let (cfg, keys) = setup(63);
    let dir = tempfile::tempdir().unwrap();
    let db = Storage::open(dir.path()).unwrap();
    let mut l = Ledger::new_with_store(balances(&cfg), Some(&db), &cfg).unwrap();
    assert_eq!(l.params.domain_size, 1024);
    let key = BlsKeypair::generate().unwrap();
    let register = Tx::Register(Registration::new(l.genesis_id(), &key));
    let foreign = Tx::Register(Registration::new([0; 32], &key));
    let mut fake = register.clone();
    if let Tx::Register(r) = &mut fake {
        r.sig[0] ^= 1;
    }
    assert_eq!(
        apply_batch(&mut l, &[fake, foreign, register.clone(), register]).len(),
        1
    );
    assert_eq!(l.balances.len(), 65);
    assert_eq!(l.balances[64], 0);
    assert_eq!(l.domain_size, 128);
    let vote = Tx::Gov(GovProposal::new(
        l.genesis_id(),
        64,
        "set_min_fee 0".into(),
        &key,
    ));
    assert!(vote.verify(&l).is_err());
    let deposit = spend(&l, &keys[0], 1, 64, 20);
    assert_eq!(apply_batch(&mut l, &[deposit]).len(), 1);
    db.save_accounts(&l).unwrap();
    drop(db);
    let db = Storage::open(dir.path()).unwrap();
    let mut changed = cfg.clone();
    changed.initial_balances.swap(1, 2);
    assert!(Ledger::new_with_store(vec![], Some(&db), &changed).is_err());
    let mut local = cfg.clone();
    local.rpc_port += 10;
    let mut restored = Ledger::new_with_store(vec![], Some(&db), &local).unwrap();
    assert_eq!(restored.owners(), l.owners());
    assert_eq!(restored.commitment, l.commitment);
    let pay = spend(&restored, &key, 64, 2, 8);
    assert_eq!(apply_batch(&mut restored, &[pay]).len(), 1);
    assert_eq!(restored.balances[64], 10);
}

#[test]
fn reject_unbound_legacy_snapshots_and_invalid_genesis_keys() {
    let (mut cfg, _) = setup(2);
    let dir = tempfile::tempdir().unwrap();
    let db = Storage::open(dir.path()).unwrap();
    db.save_balances(&balances(&cfg)).unwrap();
    assert!(Ledger::new_with_store(vec![], Some(&db), &cfg).is_err());
    cfg.initial_balances[2].0 = cfg.initial_balances[1].0.clone();
    assert!(cfg.validate_genesis().is_err());
    cfg.initial_balances[2].0 = "00".repeat(48);
    assert!(cfg.validate_genesis().is_err());
}

#[test]
fn only_proofs_can_change_during_the_signed_window() {
    use your_coin::tx::TRANSFER_WINDOW;
    let (cfg, keys) = setup(4);
    let mut l = Ledger::new(balances(&cfg), &cfg).unwrap();
    l.set_current_round(42);
    let mut waiting = spend(&l, &keys[0], 1, 2, 15);
    let original = waiting.signature().to_owned();
    let unrelated = spend(&l, &keys[2], 3, 4, 9);
    l.set_current_round(43);
    assert_eq!(apply_batch(&mut l, &[unrelated]).len(), 1);
    assert!(waiting.verify(&l).is_err());
    assert!(apply_batch(&mut l, &[waiting.clone()]).is_empty());
    waiting.refresh_pending(&l).unwrap();
    assert_eq!(waiting.signature(), original);
    waiting.verify(&l).unwrap();
    for i in 0..5 {
        let mut tampered = waiting.clone();
        let Tx::Transfer(t) = &mut tampered else {
            unreachable!()
        };
        match i {
            0 => t.amt += 1,
            1 => t.to = 4,
            2 => t.signed_at += 1,
            3 => t.nonce += 1,
            _ => t.fee += 1,
        }
        assert!(tampered.refresh_pending(&l).is_err());
    }
    let mut invalid = waiting.clone();
    let Tx::Transfer(t) = &mut invalid else {
        unreachable!()
    };
    t.pi_out.push(0);
    assert!(invalid.verify(&l).is_err());
    let mut replay = l.clone();
    assert_eq!(apply_batch(&mut replay, &[waiting.clone()]).len(), 1);
    assert!(waiting.refresh_pending(&replay).is_err());
    l.set_current_round(42 + TRANSFER_WINDOW);
    waiting.verify(&l).unwrap();
    assert!(waiting.refresh_pending(&l).is_err());
    l.set_current_round(43 + TRANSFER_WINDOW);
    assert!(waiting.verify(&l).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_transfer_survives_certification_of_another_block() {
    use sha2::{Digest, Sha256};
    use std::{
        collections::VecDeque,
        sync::{Arc, Mutex, RwLock},
        time::Duration,
    };
    use your_coin::{consensus::run_persistent_committee, p2p::P2PNode, vrf::VrfKeypair};
    let (mut cfg, keys) = setup(4);
    cfg.initial_stakes = vec![(1, 10)];
    let vrf = VrfKeypair::for_validator(&keys[0]).unwrap();
    cfg.validator_vrf_keys = vec![hex::encode(&vrf.pk)];
    cfg.block_time_secs = 1;
    cfg.max_block_size = 800;
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::open(dir.path()).unwrap();
    let l = Ledger::new_with_store(balances(&cfg), Some(&store), &cfg).unwrap();
    let a = spend(&l, &keys[0], 1, 2, 10);
    let b = spend(&l, &keys[2], 3, 4, 20);
    let ids = [&a, &b].map(|t| hex::encode(Sha256::digest(t.signature())));
    let pool = Arc::new(Mutex::new(VecDeque::from([a, b])));
    let live = Arc::new(RwLock::new(l));
    let node =
        P2PNode::ephemeral("/ip4/127.0.0.1/tcp/0".parse().unwrap(), cfg.gossip_params()).unwrap();
    let committee = [keys[0].public];
    let session = run_persistent_committee(
        node,
        live.clone(),
        pool.clone(),
        keys[0].clone(),
        vrf,
        1,
        &committee,
        None,
        None,
        Some(store.clone()),
    );
    tokio::select! {
        result=session=>panic!("validator exited: {result:?}"),
        _=tokio::time::sleep(Duration::from_secs(25))=>panic!("second receipt missing"),
        _=async {while store.receipt(&ids[1]).unwrap().is_none(){tokio::time::sleep(Duration::from_millis(100)).await;}}=>{}
    }
    assert_eq!(store.receipt(&ids[0]).unwrap(), Some(1));
    assert_eq!(store.receipt(&ids[1]).unwrap(), Some(2));
    assert_eq!(live.read().unwrap().balances, [804, 278, 110, 78, 120]);
    assert!(pool.lock().unwrap().is_empty());
}
