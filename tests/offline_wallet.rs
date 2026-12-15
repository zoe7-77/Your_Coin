use ark_serialize::CanonicalSerialize;
use std::{
    fs,
    io::Write,
    process::{Command, Output, Stdio},
};
use your_coin::{consensus::apply_batch, Config, Ledger, Tx};

#[test]
fn create_verify_and_sign_with_an_offline_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("offline.ycwallet");
    let run = |args: &[&str], pass: &[u8]| -> Output {
        let mut proc = Command::new(env!("CARGO_BIN_EXE_yourcoin-wallet"))
            .arg(args[0])
            .arg(&path)
            .args(&args[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        proc.stdin.take().unwrap().write_all(pass).unwrap();
        proc.wait_with_output().unwrap()
    };
    let pass = b"temporary test password\n";
    let new = run(&["new"], pass);
    assert!(new.status.success(), "{:?}", new.stderr);
    let pk = String::from_utf8(new.stdout).unwrap().trim().to_owned();
    assert_eq!(pk.len(), 96);
    let original = fs::read(&path).unwrap();
    assert!(!run(&["new"], pass).status.success());
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!run(&["public"], b"wrong password\n").status.success());
    assert_eq!(
        String::from_utf8(run(&["public"], pass).stdout)
            .unwrap()
            .trim(),
        pk
    );

    let mut cfg = Config {
        min_fee: 2,
        ..Config::default()
    };
    cfg.initial_balances[1] = (pk, 100);
    cfg.initial_balances[2].1 = 10;
    let config = dir.path().join("genesis.toml");
    cfg.save(&config).unwrap();
    let mut ledger = Ledger::new(cfg.initial_balances.iter().map(|p| p.1).collect(), &cfg).unwrap();
    ledger.set_current_round(81);
    let mut root = Vec::new();
    ledger.commitment.serialize_uncompressed(&mut root).unwrap();
    let snapshot = serde_json::json!({
        "accounts":ledger.owners(),"height":81,"chain_id":ledger.genesis_id(),
        "fee":2,"fee_display":"2","balances":ledger.balances,"nonces":[0,0,0],
        "commitment":hex::encode(root),"kzg_hash":cfg.kzg_params_hash
    });
    let state = dir.path().join("state.json");
    fs::write(&state, snapshot.to_string()).unwrap();
    let args = [
        "sign",
        config.to_str().unwrap(),
        state.to_str().unwrap(),
        &cfg.initial_balances[2].0,
        "8",
        "2",
    ];
    let out = run(&args, pass);
    assert!(out.status.success(), "{:?}", out.stderr);
    let tx = Tx::Transfer(serde_json::from_slice(&out.stdout).unwrap());
    assert_eq!(apply_batch(&mut ledger, &[tx]).len(), 1);
    assert_eq!(ledger.balances[1..], [90, 18]);
    let mut wrong = args;
    wrong[5] = "1";
    assert!(!run(&wrong, pass).status.success());
    let mut different = cfg.clone();
    different.chain_name.push_str("-other");
    different.save(config.as_path()).unwrap();
    assert!(!run(&args, pass).status.success());
}
