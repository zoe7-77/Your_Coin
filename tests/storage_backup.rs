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
