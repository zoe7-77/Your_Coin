use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, UniversalParams, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use std::borrow::Cow;

fn kzg_trim(
    pp: &UniversalParams<Bls12_381>,
    supported_degree: usize,
) -> (Powers<'static, Bls12_381>, VerifierKey<Bls12_381>) {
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    let mut args = std::env::args().skip(1);
    let degree = args
        .next()
        .map(|s| s.parse::<usize>())
        .transpose()?
        .unwrap_or(1024);
    let path = args.next().unwrap_or_else(|| "kzg_params.bin".into());
    if degree < 2 || args.next().is_some() {
        return Err("Usage: gen_params [degree >= 2] [new output file]".into());
    }
    let pp = KZG10::<Bls12_381, DensePolynomial<_>>::setup(degree, false, &mut OsRng)?;
    let (ck, vk) = kzg_trim(&pp, degree);
    let mut bytes = Vec::new();
    ck.serialize_uncompressed(&mut bytes)?;
    vk.serialize_uncompressed(&mut bytes)?;
    let mut output = std::fs::File::create_new(path)?;
    output.write_all(&bytes)?;
    output.sync_all()?;
    println!("{}", hex::encode(Sha256::digest(&bytes)));
    Ok(())
}
