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

    reopened.save_nonces(&[0]).unwrap();
    assert!(Ledger::new_with_store(vec![0], Some(&reopened), &cfg).is_err());
}
