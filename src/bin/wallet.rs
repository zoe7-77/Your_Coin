//! Offline key generation, backup verification and transaction signing.
//! All commands read one passphrase line from a protected file or pipe.
use anyhow::{bail, ensure, Result};
use std::{
    env, fs,
    io::{self, BufRead, IsTerminal, Read},
};
use your_coin::{tx::Registration, wallet_snapshot::Snapshot, BlsKeypair, Config};
use zeroize::Zeroizing;

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let usage="yourcoin-wallet new KEY | public KEY | register KEY CONFIG | sign KEY CONFIG SNAPSHOT RECIPIENT_PUBLIC_HEX AMOUNT FEE";
    let [command, path, rest @ ..] = args.as_slice() else {
        bail!(usage)
    };
    ensure!(
        !io::stdin().is_terminal(),
        "supply a passphrase on protected stdin"
    );
    let mut line = Zeroizing::new(String::new());
    io::stdin().lock().take(4097).read_line(&mut line)?;
    let password = line.trim_end_matches(['\r', '\n']);
    ensure!(
        line.len() <= 4096 && !password.trim().is_empty(),
        "invalid passphrase input"
    );
    if command == "new" && rest.is_empty() {
        ensure!(password.chars().count() >= 12, "use at least 12 characters");
        let key = BlsKeypair::generate()?;
        key.save_to_encrypted_file(path, password)?;
        let backup = BlsKeypair::load_from_encrypted_file(path, password)?;
        ensure!(
            key.public_bytes() == backup.public_bytes(),
            "backup verification failed"
        );
        println!("{}", hex::encode(key.public_bytes()));
        return Ok(());
    }
    let key = BlsKeypair::load_from_encrypted_file(path, password)?;
    match (command.as_str(), rest) {
        ("public", []) => println!("{}", hex::encode(key.public_bytes())),
        ("register", [config]) => {
            let cfg = Config::load(config)?;
            cfg.validate_genesis()?;
            println!(
                "{}",
                serde_json::to_string(&Registration::new(cfg.genesis_id(), &key))?
            );
        }
        ("sign", [config, file, recipient, amount, fee]) => {
            let cfg = Config::load(config)?;
            let mut data = Vec::new();
            fs::File::open(file)?
                .take(4_194_305)
                .read_to_end(&mut data)?;
            ensure!(data.len() <= 4_194_304, "snapshot too large");
            let snapshot: Snapshot = serde_json::from_slice(&data)?;
            let tx = snapshot.sign_offline(&key, recipient, amount.parse()?, fee.parse()?, &cfg)?;
            println!("{}", serde_json::to_string(&tx)?);
        }
        _ => bail!(usage),
    }
    Ok(())
}
