use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use tempfile::NamedTempFile;
use your_coin::{bls::BlsKeypair, ledger::Ledger, tx::Tx, witness::Witness, Config};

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
fn test_verify_pi_out_valid() {
    let balances = vec![100u64, 0];
    let (mut cfg, _tmp) = gen_temp_config();
    let keypair = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        (hex::encode(keypair.public_bytes()), 100u64),
        (Config::default().initial_balances[2].0.clone(), 0),
    ];
    let ledger = Ledger::new(balances.clone(), &cfg).unwrap();

    let proof_in = ledger.gen_witness(0).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 0)
        .unwrap()
        .to_bytes()
        .unwrap();

    let mut tmp = ledger.clone();
    tmp.batch_update(&[0, 1], &[50, 50]).unwrap();
    let out_from = Witness::from_proof(&tmp.gen_witness(0).unwrap(), 0).unwrap();
    let out_to = Witness::from_proof(&tmp.gen_witness(1).unwrap(), 1).unwrap();

    let tx = Tx::new(&ledger, 0, 1, 50, 0, pi_in, out_from, out_to, &keypair).unwrap();
    assert!(tx.verify(&ledger).is_ok());
}

#[test]
fn test_verify_pi_out_tampered() {
    let balances = vec![100u64, 0];
    let (mut cfg, _tmp) = gen_temp_config();
    let keypair = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        (hex::encode(keypair.public_bytes()), 100u64),
        (Config::default().initial_balances[2].0.clone(), 0),
    ];
    let ledger = Ledger::new(balances.clone(), &cfg).unwrap();

    let proof_in = ledger.gen_witness(0).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 0)
        .unwrap()
        .to_bytes()
        .unwrap();

    let mut tmp = ledger.clone();
    tmp.batch_update(&[0, 1], &[50, 50]).unwrap();
    let out_from = Witness::from_proof(&tmp.gen_witness(0).unwrap(), 0).unwrap();
    let mut out_to = Witness::from_proof(&tmp.gen_witness(1).unwrap(), 1).unwrap();
    // A changed length prefix must fail before proof verification.
    let mut bytes = out_to.to_bytes().unwrap();
    bytes[0] ^= 0x01;
    assert!(Witness::from_bytes(&bytes).is_err());
    // Keep the framing valid but change the proof itself.
    out_to.proof[0] ^= 1;

    let tx = Tx::new(&ledger, 0, 1, 50, 0, pi_in, out_from, out_to, &keypair).unwrap();
    let err = tx.verify(&ledger).unwrap_err();
    match err {
        your_coin::error::YourCoinError::InvalidWitness => {}
        e => panic!("unexpected error: {:?}", e),
    }
}

#[test]
fn test_verify_pi_out_stale() {
    let balances = vec![100u64, 0];
    let (mut cfg, _tmp) = gen_temp_config();
    let keypair = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        (hex::encode(keypair.public_bytes()), 100u64),
        (Config::default().initial_balances[2].0.clone(), 0),
    ];
    let ledger = Ledger::new(balances.clone(), &cfg).unwrap();

    let proof_in = ledger.gen_witness(0).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 0)
        .unwrap()
        .to_bytes()
        .unwrap();

    // pi_out 直接从旧账本生成，未考虑本次转账后的状态
    let out_from = Witness::from_proof(&ledger.gen_witness(0).unwrap(), 0).unwrap();
    let out_to = Witness::from_proof(&ledger.gen_witness(1).unwrap(), 1).unwrap();

    let tx = Tx::new(&ledger, 0, 1, 50, 0, pi_in, out_from, out_to, &keypair).unwrap();
    let err = tx.verify(&ledger).unwrap_err();
    match err {
        your_coin::error::YourCoinError::InvalidWitness => {}
        e => panic!("unexpected error: {:?}", e),
    }
}

#[test]
fn test_verify_does_not_change_nonce() {
    let balances = vec![100u64, 0];
    let (mut cfg, _tmp) = gen_temp_config();
    let keypair = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        (hex::encode(keypair.public_bytes()), 100u64),
        (Config::default().initial_balances[2].0.clone(), 0),
    ];
    let ledger = Ledger::new(balances.clone(), &cfg).unwrap();

    let proof_in = ledger.gen_witness(0).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 0)
        .unwrap()
        .to_bytes()
        .unwrap();

    let mut tmp = ledger.clone();
    tmp.batch_update(&[0, 1], &[50, 50]).unwrap();
    let out_from = Witness::from_proof(&tmp.gen_witness(0).unwrap(), 0).unwrap();
    let out_to = Witness::from_proof(&tmp.gen_witness(1).unwrap(), 1).unwrap();

    let tx = Tx::new(&ledger, 0, 1, 50, 0, pi_in, out_from, out_to, &keypair).unwrap();

    // nonce should remain unchanged after verification
    assert_eq!(
        ledger.nonces[0].load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert!(tx.verify(&ledger).is_ok());
    assert_eq!(
        ledger.nonces[0].load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    // verify again and still unchanged
    assert!(tx.verify(&ledger).is_ok());
    assert_eq!(
        ledger.nonces[0].load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}
#[test]
fn test_verify_invalid_from_index() {
    let balances = vec![100u64];
    let (mut cfg, _tmp) = gen_temp_config();
    let keypair = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![(hex::encode(keypair.public_bytes()), 100u64)];
    let ledger = Ledger::new(balances, &cfg).unwrap();

    let proof_in = ledger.gen_witness(0).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 0)
        .unwrap()
        .to_bytes()
        .unwrap();
    let out_from = Witness::from_proof(&proof_in, 0).unwrap();
    let out_to = Witness::from_proof(&proof_in, 0).unwrap();

    // use invalid from index 5
    let tx = Tx::new(&ledger, 5, 0, 1, 0, pi_in, out_from, out_to, &keypair).unwrap();
    let err = tx.verify(&ledger).unwrap_err();
    match err {
        your_coin::error::YourCoinError::InvalidAccount => {}
        e => panic!("unexpected error: {:?}", e),
    }
}
