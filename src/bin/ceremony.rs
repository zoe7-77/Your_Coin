//! Experimental sequential update of the two G1 power sequences used by YourCoin.
use anyhow::{bail, ensure, Result};
use ark_bls12_381::{Bls12_381 as B, Fr, G1Affine, G1Projective};
use ark_ec::{pairing::Pairing, AffineRepr, CurveGroup, VariableBaseMSM};
use ark_ff::{PrimeField, UniformRand, Zero};
use ark_poly_commit::kzg10::{Powers, VerifierKey};
use ark_serialize::{CanonicalDeserialize, CanonicalSerialize};
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
};
use zeroize::Zeroizing;

#[path = "ceremony/transcript.rs"]
mod transcript;

struct Params(Powers<'static, B>, VerifierKey<B>);
fn encode(v: &impl CanonicalSerialize) -> Result<Vec<u8>> {
    let mut out = vec![];
    v.serialize_uncompressed(&mut out)?;
    Ok(out)
}
fn read(path: &str) -> Result<Vec<u8>> {
    let mut data = vec![];
    File::open(path)?.take(4_194_305).read_to_end(&mut data)?;
    ensure!(data.len() <= 4_194_304, "oversized transcript");
    Ok(data)
}
fn save(path: &str, data: &[u8]) -> Result<()> {
    let mut f = File::create_new(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}
fn hash(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}
impl Params {
    fn parse(data: &[u8]) -> Result<Self> {
        let mut bytes = data;
        let p = Powers::<B>::deserialize_uncompressed(&mut bytes)?;
        let v = VerifierKey::<B>::deserialize_uncompressed(&mut bytes)?;
        ensure!(
            bytes.is_empty()
                && p.powers_of_g.len() >= 3
                && p.powers_of_g.len() == p.powers_of_gamma_g.len()
        );
        ensure!(
            p.powers_of_g[0] == v.g
                && p.powers_of_gamma_g[0] == v.gamma_g
                && !v.h.is_zero()
                && !v.beta_h.is_zero()
                && v.h != v.beta_h
        );
        for (i, points) in [&p.powers_of_g, &p.powers_of_gamma_g]
            .into_iter()
            .enumerate()
        {
            ensure!(points.iter().all(|x| !x.is_zero()));
            // Batch the adjacent-power pairing equations with transcript-bound coefficients.
            let r = Fr::from_le_bytes_mod_order(&hash(
                &[b"YourCoin/powers/v5".as_slice(), &hash(data), &[i as u8]].concat(),
            ));
            ensure!(!r.is_zero());
            let n = points.len() - 1;
            let scalars: Vec<_> = std::iter::successors(Some(Fr::from(1u64)), |x| Some(*x * r))
                .take(n)
                .collect();
            let a = G1Projective::msm_unchecked(&points[..n], &scalars);
            let b = G1Projective::msm_unchecked(&points[1..], &scalars);
            ensure!(
                B::pairing(a, v.beta_h) == B::pairing(b, v.h),
                "inconsistent powers"
            );
        }
        Ok(Self(p, v))
    }
    fn bytes(&self) -> Result<Vec<u8>> {
        Ok([encode(&self.0)?, encode(&self.1)?].concat())
    }
}
fn challenge(before: &[u8], after: &[u8], public: G1Affine, r: G1Affine) -> Result<Fr> {
    Ok(Fr::from_le_bytes_mod_order(&hash(
        &[
            b"YourCoin/contribution/v5".as_slice(),
            &hash(before),
            &hash(after),
            &encode(&(public, r))?,
        ]
        .concat(),
    )))
}
fn contribute(before: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let Params(mut p, mut v) = Params::parse(before)?;
    let delta = Zeroizing::new(Fr::rand(&mut OsRng));
    let nonce = Zeroizing::new(Fr::rand(&mut OsRng));
    ensure!(!delta.is_zero() && *delta != Fr::from(1u64) && !nonce.is_zero());
    for seq in [&mut p.powers_of_g, &mut p.powers_of_gamma_g] {
        let mut power = Zeroizing::new(Fr::from(1u64));
        for x in seq.to_mut() {
            *x = (*x * *power).into_affine();
            *power *= *delta;
        }
    }
    v.beta_h = (v.beta_h * *delta).into_affine();
    v.prepared_beta_h = v.beta_h.into();
    let public = (v.g * *delta).into_affine();
    let r = (v.g * *nonce).into_affine();
    let after = Params(p, v).bytes()?;
    let response = *nonce + challenge(before, &after, public, r)? * *delta;
    Ok((after, encode(&(public, r, response))?))
}
fn verify(before: &[u8], after: &[u8], mut proof: &[u8]) -> Result<()> {
    let Params(p, v) = Params::parse(before)?;
    let Params(q, w) = Params::parse(after)?;
    ensure!(
        p.size() == q.size()
            && v.g == w.g
            && v.gamma_g == w.gamma_g
            && v.h == w.h
            && v.beta_h != w.beta_h
    );
    let (public, r, z) = <(G1Affine, G1Affine, Fr)>::deserialize_uncompressed(&mut proof)?;
    ensure!(proof.is_empty() && !r.is_zero() && !public.is_zero());
    ensure!(
        B::pairing(public, v.beta_h) == B::pairing(v.g, w.beta_h),
        "wrong predecessor"
    );
    ensure!(
        v.g * z == r.into_group() + public * challenge(before, after, public, r)?,
        "bad contribution proof"
    );
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [op, dir, initial, list] if op == "audit" => {
            return transcript::run(dir, initial, list, None)
        }
        [op, dir, initial, list, n, key] if op == "attest" => {
            return transcript::run(dir, initial, list, Some((n, key)))
        }
        _ => {}
    }
    let [op, old, new, file] = args.as_slice() else {
        bail!("ceremony contribute|verify OLD NEW PROOF | audit DIR INITIAL_HASH ROSTER_HASH | attest DIR INITIAL_HASH ROSTER_HASH STEP KEY")
    };
    let before = read(old)?;
    let (after, proof) = match op.as_str() {
        "contribute" => contribute(&before)?,
        "verify" => (read(new)?, read(file)?),
        _ => bail!("expected contribute or verify"),
    };
    verify(&before, &after, &proof)?;
    if op == "contribute" {
        save(file, &proof)?;
        save(new, &after)?;
    }
    println!(
        "{} -> {}",
        hex::encode(hash(&before)),
        hex::encode(hash(&after))
    );
    Ok(())
}
#[test]
fn two_contributions_and_tampering() -> Result<()> {
    use ark_poly::univariate::DensePolynomial;
    use ark_poly_commit::kzg10::KZG10;
    use std::borrow::Cow;
    let pp = KZG10::<B, DensePolynomial<Fr>>::setup(8, false, &mut OsRng)?;
    let initial = Params(
        Powers {
            powers_of_g: Cow::Owned(pp.powers_of_g.clone()),
            powers_of_gamma_g: Cow::Owned((0..=8).map(|i| pp.powers_of_gamma_g[&i]).collect()),
        },
        VerifierKey {
            g: pp.powers_of_g[0],
            gamma_g: pp.powers_of_gamma_g[&0],
            h: pp.h,
            beta_h: pp.beta_h,
            prepared_h: pp.prepared_h,
            prepared_beta_h: pp.prepared_beta_h,
        },
    )
    .bytes()?;
    let (first, p) = contribute(&initial)?;
    verify(&initial, &first, &p)?;
    let (second, mut q) = contribute(&first)?;
    verify(&first, &second, &q)?;
    assert!(verify(&initial, &second, &q).is_err());
    q[0] ^= 1;
    assert!(verify(&first, &second, &q).is_err());
    let mut inconsistent = Params::parse(&second)?;
    inconsistent.0.powers_of_g.to_mut().swap(1, 2);
    assert!(Params::parse(&inconsistent.bytes()?).is_err());
    Ok(())
}
