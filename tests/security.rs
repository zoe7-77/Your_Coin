use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use tempfile::NamedTempFile;
use your_coin::{
    bls::{BlsAggSignature, BlsKeypair, BlsSignature},
    ledger::Ledger,
    tx::Tx,
    witness::Witness,
    Config,
};

#[allow(clippy::field_reassign_with_default)]
fn gen_temp_config() -> (Config, NamedTempFile) {
    let mut tmp = NamedTempFile::new().unwrap();
    let rng = &mut thread_rng();
    let degree: usize = 8;
    let pp = KZG10::<Bls12_381, DensePolynomial<_>>::setup(degree, false, rng).unwrap();
    let powers_of_g = pp.powers_of_g[..=degree].to_vec();
    let powers_of_gamma_g = (0..=degree).map(|i| pp.powers_of_gamma_g[&i]).collect();
    let powers: Powers<Bls12_381> = Powers {
        powers_of_g: Cow::Owned(powers_of_g),
        powers_of_gamma_g: Cow::Owned(powers_of_gamma_g),
    };
    let vk: VerifierKey<Bls12_381> = VerifierKey {
        g: pp.powers_of_g[0],
        gamma_g: pp.powers_of_gamma_g[&0],
        h: pp.h,
        beta_h: pp.beta_h,
        prepared_h: pp.prepared_h.clone(),
        prepared_beta_h: pp.prepared_beta_h.clone(),
    };
    powers.serialize_uncompressed(&mut tmp).unwrap();
    vk.serialize_uncompressed(&mut tmp).unwrap();
    let mut cfg = Config::default();
    cfg.kzg_params_path = tmp.path().to_string_lossy().into();
    cfg.kzg_params_hash = String::new();
    (cfg, tmp)
}

#[test]
fn test_invalid_signer_rejected() {
    let msg = b"test message";
    let signer = BlsKeypair::generate().expect("test");
    let bad_signer = BlsKeypair::generate().expect("test");
    let sig = BlsSignature::sign(&signer.secret, msg, your_coin::bls::DST_TX_SIG);
    let agg = BlsAggSignature::aggregate(&[sig]).expect("agg");
    // Verify against wrong public key
    assert!(!agg.verify(&[bad_signer.public], msg, your_coin::bls::DST_TX_SIG));
}

#[test]
fn test_replay_old_nonce() {
    // Use witness replay as nonce replay analogue
    let (mut cfg, _tmp) = gen_temp_config();
    let keypair = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        (hex::encode(keypair.public_bytes()), 100u64),
        (Config::default().initial_balances[2].0.clone(), 0),
    ];
    let mut ledger = Ledger::new(vec![100u64, 0], &cfg).unwrap();

    // create tx from account 0 to 1
    let proof_in = ledger.gen_witness(0).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 0)
        .unwrap()
        .to_bytes()
        .unwrap();

    let mut tmp = ledger.clone();
    tmp.batch_update(&[0, 1], &[50, 50]).unwrap();
    let out_from = Witness::from_proof(&tmp.gen_witness(0).unwrap(), 0).unwrap();
    let out_to = Witness::from_proof(&tmp.gen_witness(1).unwrap(), 1).unwrap();
    let tx = Tx::new(
        &ledger,
        0,
        1,
        50,
        0,
        pi_in.clone(),
        out_from,
        out_to,
        &keypair,
    )
    .unwrap();

    assert!(tx.verify(&ledger).is_ok());

    // apply tx to ledger
    ledger.transfer(0, 1, 50).unwrap();

    // replay same tx should fail due to stale witness (old nonce analogue)
    assert!(tx.verify(&ledger).is_err());
}

#[test]
fn test_duplicate_signer_indices() {
    let msg = b"dup";
    let k1 = BlsKeypair::generate().expect("test");
    let k2 = BlsKeypair::generate().expect("test");
    let sig1 = BlsSignature::sign(&k1.secret, msg, your_coin::bls::DST_TX_SIG);
    let sig2 = BlsSignature::sign(&k2.secret, msg, your_coin::bls::DST_TX_SIG);
    let agg = BlsAggSignature::aggregate(&[sig1, sig2]).expect("agg");
    // Duplicate signer indices when verifying
    assert!(!agg.verify(&[k1.public, k1.public], msg, your_coin::bls::DST_TX_SIG));
}

#[test]
fn encrypted_wallet_requires_password_and_private_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet");
    let key = BlsKeypair::generate().unwrap();
    key.save_to_encrypted_file(&path, "test passphrase")
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(BlsKeypair::load_from_encrypted_file(&path, "wrong").is_err());
    let loaded = BlsKeypair::load_from_encrypted_file(&path, "test passphrase").unwrap();
    assert_eq!(loaded.public_bytes(), key.public_bytes());
}
