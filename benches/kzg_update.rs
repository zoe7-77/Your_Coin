use criterion::{criterion_group, criterion_main, Criterion};
use your_coin::{config::Config, ledger::Ledger};

fn bench_updates(c: &mut Criterion) {
    let cfg = Config::default();
    let mut ledger = Ledger::new(vec![0u64; 1024], &cfg).unwrap();

    c.bench_function("full_recompute", |b| {
        b.iter(|| {
            ledger.update_balance(0, 1).unwrap();
        })
    });

    c.bench_function("incremental_update", |b| {
        b.iter(|| {
            ledger.update_balance(0, 2).unwrap();
        })
    });
}

criterion_group!(benches, bench_updates);
criterion_main!(benches);
