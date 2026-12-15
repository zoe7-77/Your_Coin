//! Local capacity measurement with synthetic public identities, never a deployable genesis.
use anyhow::{ensure, Result};
use blst::min_pk::AggregatePublicKey;
use std::time::Instant;
use your_coin::{ledger::MAX_ACCOUNTS, BlsKeypair, Config, Ledger, Storage};

fn main() -> Result<()> {
    let size = std::env::args()
        .nth(1)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(MAX_ACCOUNTS);
    ensure!((3..=MAX_ACCOUNTS).contains(&size));
    let dir = tempfile::tempdir()?;
    let mirror = std::env::args().nth(2);
    ensure!(
        mirror.as_deref().is_none_or(|arg| arg == "--mirror"),
        "expected [SIZE] [--mirror]"
    );
    let backup = tempfile::tempdir()?;
    let start = Instant::now();
    let mut cfg = Config::default();
    cfg.initial_balances.truncate(1);
    cfg.initial_balances.reserve(size - 1);
    // Distinct multiples of a fresh group element. No private keys are retained.
    let base = BlsKeypair::generate()?.public;
    let mut point = AggregatePublicKey::from_public_key(&base);
    for i in 1..size {
        cfg.initial_balances
            .push((hex::encode(point.to_public_key().to_bytes()), i as u64 + 10));
        point
            .add_public_key(&base, false)
            .expect("valid group element");
    }
    println!("slots={size} identities={:?}", start.elapsed());
    let t = Instant::now();
    cfg.validate()?;
    cfg.validate_genesis()?;
    println!("validate={:?}", t.elapsed());
    let t = Instant::now();
    let db = Storage::open(dir.path())?;
    let balances = cfg.initial_balances.iter().map(|x| x.1).collect();
    let mut ledger = Ledger::new_with_store(balances, Some(&db), &cfg)?;
    println!("create_and_persist={:?}", t.elapsed());
    if mirror.is_some() {
        let t = Instant::now();
        db.enable_backup(backup.path())?;
        println!("mirror_seed={:?}", t.elapsed());
    }
    let t = Instant::now();
    let total = ledger.total_supply();
    ledger.transfer(1, size - 1, 5)?;
    let save = Instant::now();
    db.save_accounts(&ledger)?;
    let save_elapsed = save.elapsed();
    let root = ledger.commitment;
    println!(
        "transfer_and_save={:?} save_only={save_elapsed:?} disk_bytes={}",
        t.elapsed(),
        db_size(dir.path())?
    );
    // Repeat with both basis commitments warm, returning to the same state.
    let mut samples = Vec::new();
    for i in 0..10 {
        let (from, to) = if i % 2 == 0 {
            (size - 1, 1)
        } else {
            (1, size - 1)
        };
        ledger.transfer(from, to, 1)?;
        let t = Instant::now();
        db.save_accounts(&ledger)?;
        samples.push(t.elapsed());
    }
    samples.sort();
    println!(
        "warm_saves={} median={:?} max={:?}",
        samples.len(),
        (samples[4] + samples[5]) / 2,
        samples[9]
    );
    ensure!(ledger.commitment == root);
    drop(ledger);
    drop(db);
    let t = Instant::now();
    let db = Storage::open(dir.path())?;
    let restored = Ledger::new_with_store(vec![], Some(&db), &cfg)?;
    ensure!(
        restored.owners().len() == size
            && restored
                .owners()
                .iter()
                .zip(&cfg.initial_balances)
                .all(|(a, (b, _))| a == b)
    );
    ensure!(restored.balances[1] == 6 && restored.balances[size - 1] == size as u64 + 14);
    ensure!(restored.commitment == root && restored.total_supply() == total);
    println!(
        "reopen_and_verify={:?} total={:?}",
        t.elapsed(),
        start.elapsed()
    );
    if mirror.is_some() {
        let copy = Storage::open(backup.path())?;
        let mirrored = Ledger::new_with_store(vec![], Some(&copy), &cfg)?;
        ensure!(
            mirrored.commitment == root
                && mirrored.balances == restored.balances
                && mirrored.owners() == restored.owners()
        );
        println!(
            "mirror_verified=true mirror_disk_bytes={}",
            db_size(backup.path())?
        );
    }
    Ok(())
}

fn db_size(dir: &std::path::Path) -> Result<u64> {
    let mut n = 0;
    for entry in std::fs::read_dir(dir)? {
        let e = entry?;
        let m = e.metadata()?;
        if m.is_dir() {
            n += db_size(&e.path())?
        } else if m.is_file() {
            n += m.len()
        }
    }
    Ok(n)
}
