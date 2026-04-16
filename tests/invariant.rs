use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use quickcheck::quickcheck;
use rand::thread_rng;
use std::borrow::Cow;
use tempfile::NamedTempFile;
use your_coin::{ledger::Ledger, Config};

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

quickcheck! {
    fn total_supply_constant(ops: Vec<(u8, u8, u8)>) -> bool {
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(vec![100, 100, 100], &cfg).unwrap();
        let total = ledger.total_supply();
        for (f, t, a) in ops {
            let from = (f as usize) % 3;
            let to = (t as usize) % 3;
            let amt = (a as u64) % 50;
            if ledger.balances[from] >= amt {
                let _ = ledger.transfer(from, to, amt);
            }
        }
        ledger.total_supply() == total
    }
}
