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
