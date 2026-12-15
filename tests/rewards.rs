use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use tempfile::NamedTempFile;
use your_coin::ledger::{ANNUAL_INFLATION_AMOUNT, ARCHIVE_REWARD, VOTING_REWARD};
use your_coin::{Config, Ledger, RegistrationTracker, Storage};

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

    let cfg = Config {
        kzg_params_path: tmp.path().to_string_lossy().into(),
        kzg_params_hash: String::new(),
        ..Default::default()
    };
    (cfg, tmp)
}

#[test]
fn test_registration_tiers_and_ip_limits() {
    let reg = RegistrationTracker::new();

    assert_eq!(reg.register("1.1.1.1").unwrap(), 100_000);
    assert!(reg.register("1.1.1.1").is_none());

    for i in 0..999 {
        let ip = format!("2.2.2.{}", i);
        assert!(reg.register(&ip).is_some());
    }
    assert!(reg.register("1.1.1.1").is_none());
    reg.register("3.3.3.3").unwrap();
    assert_eq!(reg.register("1.1.1.1").unwrap(), 100_000);

    for i in 0..98_998 {
        let ip = format!("4.4.4.{}", i);
        reg.register(&ip).unwrap();
    }

    assert_eq!(reg.total(), 100_000);
    assert_eq!(reg.register("5.5.5.5").unwrap(), 10_000);

    for i in 0..99_999 {
        let ip = format!("6.6.6.{}", i);
        reg.register(&ip).unwrap();
    }

    assert_eq!(reg.total(), 200_000);
    assert_eq!(reg.register("7.7.7.7").unwrap(), 100);
}

#[test]
fn test_inflation_payout() {
    let (cfg, _tmp) = gen_temp_config();
    let mut ledger = Ledger::new(vec![3000, 0, 0], &cfg).unwrap();
    let (minted, rewarded) = ledger.apply_annual_inflation(&[1, 2]).unwrap();
    let expected = ANNUAL_INFLATION_AMOUNT;
    assert_eq!(minted, expected);
    assert_eq!(rewarded, 2);
    assert_eq!(ledger.balances[1], VOTING_REWARD);
    assert_eq!(ledger.balances[2], VOTING_REWARD);
    assert_eq!(
        ledger.balances[Ledger::GENESIS_INDEX],
        3000 + expected - 2 * VOTING_REWARD
    );
}

#[test]
fn test_archive_rewards_and_penalties() {
    let (cfg, _tmp) = gen_temp_config();
    let mut ledger = Ledger::new(vec![5000, 0], &cfg).unwrap();
    let archiver = 1usize;

    // success reward
    ledger.apply_archive_result(archiver, true).unwrap();
    assert_eq!(ledger.balances[archiver], ARCHIVE_REWARD);
    assert_eq!(
        ledger.balances[Ledger::GENESIS_INDEX],
        5000 - ARCHIVE_REWARD
    );

    // failure penalty
    ledger.apply_archive_result(archiver, false).unwrap();
    assert_eq!(ledger.balances[archiver], 0);
    assert_eq!(ledger.balances[Ledger::GENESIS_INDEX], 5000);
}

#[test]
fn test_full_registration_flow() {
    let (mut cfg, _tmp) = gen_temp_config();
    cfg.initial_balances = vec![("00".repeat(48), 1_000_000)];
    let store_dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(store_dir.path()).unwrap();
    let mut ledger = Ledger::new_with_store(vec![1_000_000], Some(&storage), &cfg).unwrap();
    let reg = RegistrationTracker::load_from_storage(&storage).unwrap();

    let reward = reg.register("1.1.1.1").expect("allowed");
    let idx = ledger.create_account_from_genesis(reward).unwrap();
    assert_eq!(idx, 1);
    assert_eq!(ledger.balances[idx], reward);
    reg.save_to_storage(&storage).unwrap();

    let reg2 = RegistrationTracker::load_from_storage(&storage).unwrap();
    assert_eq!(reg2.get("1.1.1.1"), 1);
    assert!(reg2.register("1.1.1.1").is_none());
}
