use your_coin::{ledger::Ledger, Config};

#[test]
fn test_current_round_not_decrease() {
    let mut cfg = Config::default();
    let mut ledger = Ledger::new(vec![100, 0], &cfg).unwrap();
    ledger.set_current_round(10);
    ledger.last_active.resize(2, 0);
    ledger.last_active[1] = 10;
    ledger.set_current_round(5);
    assert_eq!(ledger.current_round, 10);
    ledger.lazy_recycle_accounts(1).unwrap();
}
