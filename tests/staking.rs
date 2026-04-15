use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use tempfile::NamedTempFile;
use your_coin::{Config, Ledger};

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
fn test_stake_and_unstake() {
    let (cfg, _tmp) = gen_temp_config();
    let mut ledger = Ledger::new(vec![100u64], &cfg).unwrap();
    ledger.stake(0, 40).unwrap();
    assert_eq!(ledger.balances[0], 60);
    assert_eq!(ledger.stakes[0], 40);
    ledger.unstake(0, 10).unwrap();
    assert_eq!(ledger.balances[0], 70);
    assert_eq!(ledger.stakes[0], 30);
}

#[test]
fn test_slash_moves_to_genesis() {
    let (cfg, _tmp) = gen_temp_config();
    let mut ledger = Ledger::new(vec![100u64, 0], &cfg).unwrap();
    ledger.stake(1, 0).ok();
    ledger.transfer_from_genesis(1, 50).unwrap();
    ledger.stake(1, 50).unwrap();
    ledger.slash(1, 20).unwrap();
    assert_eq!(ledger.stakes[1], 30);
    assert_eq!(ledger.balances[Ledger::GENESIS_INDEX], 100 - 50 + 20);
}
