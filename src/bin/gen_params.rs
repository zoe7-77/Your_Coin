use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{KZG10, Powers, VerifierKey, UniversalParams};
use ark_serialize::CanonicalSerialize;
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use std::borrow::Cow;

fn kzg_trim(pp: &UniversalParams<Bls12_381>, mut supported_degree: usize) -> (Powers<'static, Bls12_381>, VerifierKey<Bls12_381>) {
    if supported_degree == 1 {
        supported_degree += 1;
    }
    let powers_of_g: Vec<_> = pp.powers_of_g[..=supported_degree].to_vec();
    let powers_of_gamma_g: Vec<_> = (0..=supported_degree)
        .map(|i| pp.powers_of_gamma_g[&i])
        .collect();
    let powers = Powers {
        powers_of_g: Cow::Owned(powers_of_g),
        powers_of_gamma_g: Cow::Owned(powers_of_gamma_g),
    };
    let vk = VerifierKey {
        g: pp.powers_of_g[0],
        gamma_g: pp.powers_of_gamma_g[&0],
        h: pp.h,
        beta_h: pp.beta_h,
        prepared_h: pp.prepared_h.clone(),
        prepared_beta_h: pp.prepared_beta_h.clone(),
    };
    (powers, vk)
}

fn main() {
    // allow optionally specifying the supported degree as command line arg
    let mut args = std::env::args().skip(1);
    let degree: usize = args
        .next()
        .map(|s| s.parse().expect("invalid degree"))
        .unwrap_or(64usize);
    let mut rng = OsRng;
    let pp = KZG10::<Bls12_381, DensePolynomial<_>>::setup(degree, false, &mut rng).unwrap();
    let (ck, vk) = kzg_trim(&pp, degree);
    let mut bytes = Vec::new();
    ck.serialize_uncompressed(&mut bytes).unwrap();
    vk.serialize_uncompressed(&mut bytes).unwrap();
    std::fs::write("kzg_params.bin", &bytes).unwrap();
    let hash = Sha256::digest(&bytes);
    println!("{}", hex::encode(hash));
}
