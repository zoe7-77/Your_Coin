use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use std::collections::HashMap;
use tempfile::NamedTempFile;
use your_coin::{
    apply_transactions,
    bls::BlsKeypair,
    tx::{GovProposal, Tx},
    Config, Ledger,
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
fn test_governance_updates_config() {
    let (cfg, _tmp) = gen_temp_config();
    let mut ledger = Ledger::new(vec![1000u64], &cfg).unwrap();
    let kp = BlsKeypair::generate().expect("test");
    let cmd = "set_min_fee 10".to_string();
    let tx1 = Tx::Gov(GovProposal::new(0, cmd.clone(), &kp));
    let _tx2 = Tx::Gov(GovProposal::new(0, cmd.clone(), &kp));
    let mut votes = HashMap::new();
    apply_transactions(&mut ledger, &[tx1], 0, &mut votes);
    assert_eq!(ledger.config.min_fee, 10);
}

#[test]
fn test_governance_vrf_params() {
    let (cfg, _tmp) = gen_temp_config();
    let mut ledger = Ledger::new(vec![1000u64], &cfg).unwrap();
    let kp = BlsKeypair::generate().expect("test");
    let mut votes = HashMap::new();

    let cmd1 = "set_vrf_threshold 0.25".to_string();
    let tx1 = Tx::Gov(GovProposal::new(0, cmd1.clone(), &kp));
    let _tx2 = Tx::Gov(GovProposal::new(0, cmd1.clone(), &kp));
    apply_transactions(&mut ledger, &[tx1], 0, &mut votes);
    assert!((ledger.config.vrf_threshold - 0.25).abs() < f64::EPSILON);

    let cmd2 = "set_vrf_win_limit 5".to_string();
    let t3 = Tx::Gov(GovProposal::new(0, cmd2.clone(), &kp));
    let _t4 = Tx::Gov(GovProposal::new(0, cmd2.clone(), &kp));
    apply_transactions(&mut ledger, &[t3], 0, &mut votes);
    assert_eq!(ledger.config.vrf_win_limit, 5);
}
