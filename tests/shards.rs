use your_coin::{ledger::MAX_ACCOUNTS, Config, Ledger};

#[test]
fn million_slots_cross_shard_transfer_and_root_verification() {
    let cfg = Config::default();
    let mut balances = vec![0; MAX_ACCOUNTS];
    balances[1] = 80;
    let mut l = Ledger::new(balances, &cfg).unwrap();
    let last = MAX_ACCOUNTS - 1;
    l.transfer(1, last, 20).unwrap();
    assert_eq!(l.balances[last], 20);
    assert!(l
        .verify_witness(last, 20, &l.gen_witness(last).unwrap())
        .unwrap());
    let mut proof = l.account_proof(last).unwrap();
    assert!(Ledger::verify_update_proof(
        &l.commitment,
        &proof,
        &l.params
    ));
    proof.idx -= 1024;
    assert!(!Ledger::verify_update_proof(
        &l.commitment,
        &proof,
        &l.params
    ));
    assert!(l.transfer(1, MAX_ACCOUNTS, 1).is_err());
    assert_eq!(
        l.commitment,
        Ledger::new(l.balances.clone(), &cfg).unwrap().commitment
    );
}

#[test]
fn growth_into_partial_second_shard() {
    let cfg = Config::default();
    let mut b = vec![0; 1024];
    b[1] = 50;
    let mut l = Ledger::new(b, &cfg).unwrap();
    l.transfer(1, 1024, 10).unwrap();
    l.transfer(1024, 1025, 5).unwrap();
    assert_eq!(
        l.commitment,
        Ledger::new(l.balances.clone(), &cfg).unwrap().commitment
    );
    for i in [1, 1024, 1025] {
        assert!(Ledger::verify_update_proof(
            &l.commitment,
            &l.account_proof(i).unwrap(),
            &l.params
        ));
    }
}
