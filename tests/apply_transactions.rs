use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use std::collections::HashMap;
use tempfile::NamedTempFile;
use your_coin::{
    apply_transactions, bls::BlsKeypair, ledger::Ledger, tx::Tx, witness::Witness, Config,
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
fn test_reject_invalid_transaction() {
    let (mut cfg, _tmp) = gen_temp_config();
    let kp = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        ("".into(), 1000u64),
        (hex::encode(kp.public_bytes()), 100u64),
        (Config::default().initial_balances[2].0.clone(), 0u64),
    ];
    let mut ledger = Ledger::new(vec![1000u64, 100, 0], &cfg).unwrap();

    let proof_in = ledger.gen_witness(1).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 1)
        .unwrap()
        .to_bytes()
        .unwrap();

    let mut tmp = ledger.clone();
    tmp.batch_update(&[1, 2], &[50, 50]).unwrap();
    let out_from = Witness::from_proof(&tmp.gen_witness(1).unwrap(), 1).unwrap();
    let out_to = Witness::from_proof(&tmp.gen_witness(2).unwrap(), 2).unwrap();

    let mut tx = Tx::new(&ledger, 1, 2, 50, 0, pi_in, out_from, out_to, &kp).unwrap();
    if let Tx::Transfer(ref mut t) = tx {
        t.sig[0] ^= 0x01; // corrupt signature
    }

    let mut votes = HashMap::new();
    apply_transactions(&mut ledger, &[tx], 2, &mut votes);

    use std::sync::atomic::Ordering;
    assert_eq!(ledger.nonces[1].load(Ordering::SeqCst), 0);
    assert_eq!(ledger.balances[1], 100);
    // Invalid batches cannot earn rewards
    assert_eq!(ledger.balances[2], 0);
}

#[test]
fn test_nonce_unchanged_on_insufficient_balance() {
    let (mut cfg, _tmp) = gen_temp_config();
    let kp = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        ("".into(), 1000u64),
        (hex::encode(kp.public_bytes()), 10u64),
        (Config::default().initial_balances[2].0.clone(), 0u64),
    ];
    let mut ledger = Ledger::new(vec![1000u64, 10, 0], &cfg).unwrap();

    let proof_in = ledger.gen_witness(1).unwrap();
    let pi_in = Witness::from_proof(&proof_in, 1)
        .unwrap()
        .to_bytes()
        .unwrap();

    let out_from = Witness::from_proof(&proof_in, 1).unwrap();
    let out_to = Witness::from_proof(&ledger.gen_witness(2).unwrap(), 2).unwrap();

    let tx = Tx::new(&ledger, 1, 2, 20, 0, pi_in, out_from, out_to, &kp).unwrap();

    let mut votes = HashMap::new();
    apply_transactions(&mut ledger, &[tx], 2, &mut votes);

    use std::sync::atomic::Ordering;
    assert_eq!(ledger.nonces[1].load(Ordering::SeqCst), 0);
    assert_eq!(ledger.balances[1], 10);
    assert_eq!(ledger.balances[2], 0);
}
