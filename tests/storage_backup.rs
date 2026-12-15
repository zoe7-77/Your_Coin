use your_coin::Storage;

#[test]
fn test_backup_and_restore() {
    let db_dir = tempfile::tempdir().unwrap();
    let mut store = Storage::open(db_dir.path()).unwrap();

    // original data
    store.save_balances(&[5u64, 10]).unwrap();
    store.append_cid("cid1").unwrap();

    // backup
    let backup_dir = tempfile::tempdir().unwrap();
    store.backup_to(backup_dir.path()).unwrap();

    // modify database
    store.save_balances(&[1u64, 2]).unwrap();
    store.append_cid("cid2").unwrap();

    // restore from backup
    store.restore_from(backup_dir.path()).unwrap();

    let balances = store.load_balances().unwrap().unwrap();
    assert_eq!(balances, vec![5u64, 10]);
    let cids = store.list_cids().unwrap();
    assert_eq!(cids, vec!["cid1".to_string()]);
}

#[test]
fn account_snapshots_restore_matching_nonces() {
    use std::sync::atomic::Ordering;
    use your_coin::{Config, Ledger};

    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::default();
    let store = Storage::open(dir.path()).unwrap();
    let mut ledger = Ledger::new(vec![10, 20], &cfg).unwrap();
    ledger.transfer(1, 2, 5).unwrap();
    ledger.nonces[1].store(1, Ordering::SeqCst);
    store.save_accounts(&ledger).unwrap();
    drop(store);

    let reopened = Storage::open(dir.path()).unwrap();
    let restored = Ledger::new_with_store(vec![0], Some(&reopened), &cfg).unwrap();
    assert_eq!(restored.balances, [10, 15, 5]);
    assert_eq!(restored.nonces[1].load(Ordering::SeqCst), 1);
    assert_eq!(restored.commitment, ledger.commitment);

    assert!(reopened.save_nonces(&[0]).is_err());
    assert!(reopened.save_balances(&[0]).is_err());
    assert_eq!(reopened.load_nonces().unwrap().unwrap(), [0, 1, 0]);
}

use std::sync::atomic::Ordering;
use your_coin::{Config, Ledger};

#[test]
fn mirror_reconciles_offline_changes_and_protects_newer_or_conflicting_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let cfg = Config::default();
    let mut ledger = Ledger::new(vec![10, 100, 20], &cfg).unwrap();
    let db = Storage::open(path("primary")).unwrap();
    db.save_accounts(&ledger).unwrap();
    db.enable_backup(path("mirror")).unwrap();
    db.append_cid("a").unwrap();
    drop(db);
    let db = Storage::open(path("primary")).unwrap();
    ledger.current_round = 1;
    ledger.chain.tip = [1; 32];
    ledger.stake(1, 10).unwrap();
    db.commit(&ledger, &[], Some(b"first")).unwrap();
    db.append_txs(&vec![23; 100_000]).unwrap();
    db.enable_backup(path("mirror")).unwrap();
    ledger.current_round = 2;
    ledger.chain.tip = [2; 32];
    ledger.transfer(1, 2, 7).unwrap();
    ledger.nonces[1].store(1, Ordering::SeqCst);
    db.commit(&ledger, &[], Some(b"second")).unwrap();
    db.save_registration(b"registered").unwrap();
    db.append_cid("b").unwrap();
    db.append_commitment(b"commit").unwrap();
    drop(db);

    for (name, round, tip) in [("older", 1, 1), ("fork", 2, 3), ("foreign", 3, 4)] {
        let mut config = cfg.clone();
        if name == "foreign" {
            config.chain_name.push('x');
        }
        let mut other = Ledger::new(vec![10, 100, 20], &config).unwrap();
        other.current_round = round;
        other.chain.tip = [tip; 32];
        let stale = Storage::open(path(name)).unwrap();
        stale.save_accounts(&other).unwrap();
        assert!(stale.enable_backup(path("mirror")).is_err());
    }
    let mut restored = Storage::open(path("restore")).unwrap();
    restored.restore_from(path("mirror")).unwrap();
    assert!(restored.restore_from(path("mirror")).is_err());
    drop(restored);
    for name in ["primary", "mirror", "restore"] {
        let db = Storage::open(path(name)).unwrap();
        let l = Ledger::new_with_store(vec![], Some(&db), &cfg).unwrap();
        assert_eq!(l.balances, ledger.balances);
        assert_eq!(l.stakes, ledger.stakes);
        assert_eq!(l.owners(), ledger.owners());
        assert_eq!(l.nonces[1].load(Ordering::SeqCst), 1);
        assert_eq!(l.commitment, ledger.commitment);
        assert_eq!(l.chain.tip, [2; 32]);
        assert_eq!(db.certified_block(1).unwrap().unwrap(), b"first");
        assert_eq!(db.certified_block(2).unwrap().unwrap(), b"second");
        assert_eq!(db.load_registration().unwrap().unwrap(), b"registered");
        assert_eq!(db.list_txs().unwrap(), [vec![23; 100_000]]);
        assert_eq!(db.list_cids().unwrap(), ["a", "b"]);
        assert_eq!(db.list_commits().unwrap(), [b"commit"]);
    }
}

#[test]
fn v5_migrates_only_on_success_and_rejects_bad_nonces() {
    let cfg = Config::default();
    let l = Ledger::new(vec![10, 20, 30], &cfg).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let db = sled::open(dir.path()).unwrap();
    for (k, v) in [
        (
            "owners-v5",
            bincode::serialize(&(l.genesis_id(), l.owners())).unwrap(),
        ),
        ("balances", bincode::serialize(&l.balances).unwrap()),
        ("stakes", bincode::serialize(&(&l.stakes, 5u64)).unwrap()),
        ("governance", bincode::serialize(&l.governance).unwrap()),
        (
            "chain-meta",
            bincode::serialize(&(&l.chain, &l.last_active, l.last_checked, &l.recycled)).unwrap(),
        ),
        ("nonces", bincode::serialize(&[0u64].as_slice()).unwrap()),
    ] {
        db.insert(k, v).unwrap();
    }
    drop(db);
    let open = || Storage::open(dir.path()).unwrap();
    assert!(Ledger::new_with_store(vec![], Some(&open()), &cfg).is_err());
    let db = sled::open(dir.path()).unwrap();
    db.insert("nonces", bincode::serialize(&vec![0u64, 7, 0]).unwrap())
        .unwrap();
    drop(db);
    let mut restored = Ledger::new_with_store(vec![], Some(&open()), &cfg).unwrap();
    assert_eq!(restored.current_round, 5);
    assert_eq!(restored.nonces[1].load(Ordering::SeqCst), 7);
    restored.stakes.pop();
    assert!(open().save_accounts(&restored).is_err());
    assert!(!sled::open(dir.path())
        .unwrap()
        .contains_key("accounts-v1/header")
        .unwrap());
    restored.stakes.push(0);
    open().save_accounts(&restored).unwrap();
    let db = sled::open(dir.path()).unwrap();
    assert_eq!(db.get("balances").unwrap().unwrap().as_ref(), b"pg1");
    assert!(!db.contains_key("owners-v5").unwrap());
    drop(db);
    let migrated = Ledger::new_with_store(vec![], Some(&open()), &cfg).unwrap();
    assert_eq!(migrated.commitment, l.commitment);
    assert_eq!(migrated.nonces[1].load(Ordering::SeqCst), 7);
}
