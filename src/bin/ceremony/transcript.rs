//! Independently pin the ordered roster and initial parameters before signing.
use super::{hash, read, save, verify};
use anyhow::{ensure, Result};
use std::{
    collections::HashSet,
    io::{self, BufRead, IsTerminal, Read},
    path::Path,
};
use your_coin::{bls::BlsSignature, BlsKeypair};
use zeroize::Zeroizing;

const DOMAIN: &[u8] = b"YourCoin/KZG/contribution-receipt/v1";

fn roster(bytes: &[u8]) -> Result<Vec<blst::min_pk::PublicKey>> {
    let mut seen = HashSet::new();
    let mut keys = vec![];
    for line in std::str::from_utf8(bytes)?.lines() {
        let raw = hex::decode(line)?;
        ensure!(raw.len() == 48 && keys.len() < 256, "invalid roster");
        let pk = blst::min_pk::PublicKey::key_validate(&raw)
            .map_err(|_| anyhow::anyhow!("invalid participant"))?;
        ensure!(seen.insert(pk.to_bytes()), "duplicate participant");
        keys.push(pk);
    }
    ensure!(keys.len() >= 2, "need two or more participants");
    Ok(keys)
}

fn receipt(previous: &[u8; 32], step: usize, after: &[u8], proof: &[u8]) -> [u8; 32] {
    hash(
        &[
            previous.as_slice(),
            &(step as u64).to_le_bytes(),
            &hash(after),
            &hash(proof),
        ]
        .concat(),
    )
}

fn load_key(file: &str) -> Result<BlsKeypair> {
    ensure!(
        !io::stdin().is_terminal(),
        "supply passphrase on protected stdin"
    );
    let mut line = Zeroizing::new(String::new());
    io::stdin().lock().take(4097).read_line(&mut line)?;
    ensure!(
        line.len() <= 4096 && !line.trim().is_empty(),
        "invalid password input"
    );
    Ok(BlsKeypair::load_from_encrypted_file(
        file,
        line.trim_end_matches(['\r', '\n']),
    )?)
}

pub(super) fn run(
    dir: &str,
    initial: &str,
    roster_pin: &str,
    sign: Option<(&str, &str)>,
) -> Result<()> {
    let path = |name: &str| Path::new(dir).join(name).to_string_lossy().into_owned();
    let list = read(&path("roster.txt"))?;
    ensure!(hex::encode(hash(&list)) == roster_pin, "roster mismatch");
    let keys = roster(&list)?;
    let mut before = read(&path("0.bin"))?;
    ensure!(
        hex::encode(hash(&before)) == initial,
        "initial parameters mismatch"
    );
    let mut previous = hash(&[hash(&before), hash(&list)].concat());
    let target = match sign {
        Some((n, _)) => n.parse::<usize>()?,
        None => keys.len(),
    };
    ensure!((1..=keys.len()).contains(&target), "invalid step");
    for (idx, pk) in keys.iter().take(target).enumerate() {
        let n = idx + 1;
        let after = read(&path(&format!("{n}.bin")))?;
        let proof = read(&path(&format!("{n}.proof")))?;
        let message = receipt(&previous, n, &after, &proof);
        let file = path(&format!("{n}.sig"));
        let signature = if let Some((_, keyfile)) = sign.filter(|_| n == target) {
            verify(&before, &after, &proof)?;
            let key = load_key(keyfile)?;
            ensure!(key.public == *pk, "wrong participant for step {n}");
            let bytes = BlsSignature::sign(&key.secret, &message, DOMAIN).to_bytes();
            save(&file, &bytes)?;
            bytes.to_vec()
        } else {
            let bytes = read(&file)?;
            ensure!(
                bytes.len() == 96
                    && BlsSignature::from_bytes(&bytes)
                        .is_some_and(|sig| sig.verify(pk, &message, DOMAIN)),
                "bad receipt at step {n}"
            );
            verify(&before, &after, &proof)?;
            bytes
        };
        previous = hash(&[message.as_slice(), &signature].concat());
        before = after;
        println!(
            "verified step {n} params={} transcript={}",
            hex::encode(hash(&before)),
            hex::encode(previous)
        );
    }
    Ok(())
}

#[test]
fn rejects_duplicate_participants_and_reordered_receipts() {
    let a = BlsKeypair::generate().unwrap();
    let b = BlsKeypair::generate().unwrap();
    let x = hex::encode(a.public_bytes());
    let y = hex::encode(b.public_bytes());
    assert!(roster(format!("{x}\n{x}").as_bytes()).is_err());
    let keys = roster(format!("{x}\n{y}").as_bytes()).unwrap();
    let msg = receipt(&[0; 32], 1, b"params", b"proof");
    let sig = BlsSignature::sign(&a.secret, &msg, DOMAIN);
    assert!(sig.verify(&keys[0], &msg, DOMAIN));
    assert!(!sig.verify(&keys[1], &msg, DOMAIN));
    assert!(!sig.verify(&keys[0], &receipt(&[0; 32], 2, b"params", b"proof"), DOMAIN));
    assert!(!sig.verify(&keys[0], &receipt(&[1; 32], 1, b"params", b"proof"), DOMAIN));
}
