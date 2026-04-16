use loom::sync::{Arc, Mutex};
use loom::thread;
use std::collections::VecDeque;

#[derive(Clone)]
struct SimpleLedger {
    balances: Vec<u64>,
}

#[derive(Clone, Copy)]
struct SimpleTx {
    from: usize,
    to: usize,
    amt: u64,
}

impl SimpleLedger {
    fn new(balances: Vec<u64>) -> Self {
        Self { balances }
    }

    fn transfer(&mut self, from: usize, to: usize, amt: u64) {
        if self.balances.get(from).copied().unwrap_or(0) < amt {
            return;
        }
        self.balances[from] -= amt;
        if to >= self.balances.len() {
            self.balances.resize(to + 1, 0);
        }
        self.balances[to] += amt;
    }

    fn total_supply(&self) -> u64 {
        self.balances.iter().sum()
    }
}

#[test]
fn loom_total_supply_constant() {
    loom::model(|| {
        let ledger = Arc::new(Mutex::new(SimpleLedger::new(vec![100u64, 100])));
        let pool = Arc::new(Mutex::new(VecDeque::<SimpleTx>::new()));

        let pool_p1 = Arc::clone(&pool);
        let prod1 = thread::spawn(move || {
            let tx = SimpleTx {
                from: 0,
                to: 1,
                amt: 1,
            };
            pool_p1.lock().unwrap().push_back(tx);
        });

        let pool_p2 = Arc::clone(&pool);
        let prod2 = thread::spawn(move || {
            let tx = SimpleTx {
                from: 0,
                to: 1,
                amt: 1,
            };
            pool_p2.lock().unwrap().push_back(tx);
        });

        let pool_c = Arc::clone(&pool);
        let ledger_c = Arc::clone(&ledger);
        let cons = thread::spawn(move || {
            let mut processed = 0;
            while processed < 2 {
                if let Some(tx) = { pool_c.lock().unwrap().pop_front() } {
                    processed += 1;
                    let mut l = ledger_c.lock().unwrap();
                    l.transfer(tx.from, tx.to, tx.amt);
                } else {
                    thread::yield_now();
                }
            }
        });

        prod1.join().unwrap();
        prod2.join().unwrap();
        cons.join().unwrap();
        let total = ledger.lock().unwrap().total_supply();
        assert_eq!(total, 200);
    });
}
