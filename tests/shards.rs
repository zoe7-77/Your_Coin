use your_coin::{ledger::MAX_ACCOUNTS, Config, Ledger};

#[test]
fn million_slots_cross_shard_transfer_and_root_verification() {
    let cfg = Config::default();
    let mut balances = vec![0; MAX_ACCOUNTS];
    balances[1] = 80;
    let mut l = Ledger::new(balances, &cfg).unwrap();
    let last = MAX_ACCOUNTS - 1;
    l.transfer(1, last, 20).unwrap();
    assert_eq!(l.balances[last], 20);
    assert!(l
        .verify_witness(last, 20, &l.gen_witness(last).unwrap())
        .unwrap());
    let mut proof = l.account_proof(last).unwrap();
    assert!(Ledger::verify_update_proof(
        &l.commitment,
        &proof,
        &l.params
    ));
    proof.idx -= 1024;
    assert!(!Ledger::verify_update_proof(
        &l.commitment,
        &proof,
        &l.params
    ));
    assert!(l.transfer(1, MAX_ACCOUNTS, 1).is_err());
    assert_eq!(
        l.commitment,
        Ledger::new(l.balances.clone(), &cfg).unwrap().commitment
    );
}

#[test]
fn growth_into_partial_second_shard() {
    let cfg = Config::default();
    let mut b = vec![0; 1024];
    b[1] = 50;
    let mut l = Ledger::new(b, &cfg).unwrap();
    l.transfer(1, 1024, 10).unwrap();
    l.transfer(1024, 1025, 5).unwrap();
    assert_eq!(
        l.commitment,
        Ledger::new(l.balances.clone(), &cfg).unwrap().commitment
    );
    for i in [1, 1024, 1025] {
        assert!(Ledger::verify_update_proof(
            &l.commitment,
            &l.account_proof(i).unwrap(),
            &l.params
        ));
    }
}

#[test]
fn dense_threshold_matches_v5_monomial_commitments() {
    use ark_bls12_381::{Bls12_381, Fr};
    use ark_ff::PrimeField;
    use ark_poly::{
        univariate::DensePolynomial, EvaluationDomain, Evaluations, GeneralEvaluationDomain,
    };
    use ark_poly_commit::kzg10::KZG10;
    use ark_serialize::CanonicalSerialize;
    use sha2::{Digest, Sha256};
    use your_coin::ledger::SHARD_WIDTH as N;
    // 32 nonzero pages, one identity and a partial last page. Recompute
    // both levels independently using the pre-optimization V5 algorithm.
    let mut values: Vec<_> = (0..32 * N + 1)
        .map(|i| (i as u64 * 17 + 1) % 997 + 1)
        .collect();
    values[N..2 * N].fill(0);
    values[3] = 1u64 << 63;
    let l = Ledger::new(values.clone(), &Config::default()).unwrap();
    let domain = GeneralEvaluationDomain::<Fr>::new(N).unwrap();
    let commit = |mut evals: Vec<Fr>| {
        evals.resize(N, Fr::from(0u64));
        let poly = Evaluations::from_vec_and_domain(evals, domain).interpolate();
        KZG10::<Bls12_381, DensePolynomial<Fr>>::commit(&l.params.kzg_ck, &poly, None, None)
            .unwrap()
            .0
    };
    let hashes = values
        .chunks(N)
        .enumerate()
        .map(|(i, chunk)| {
            let leaf = commit(chunk.iter().copied().map(Fr::from).collect());
            let mut bytes = Vec::new();
            leaf.serialize_compressed(&mut bytes).unwrap();
            let hash = Sha256::new()
                .chain_update(b"YourCoin/shard/v5")
                .chain_update((i as u64).to_le_bytes())
                .chain_update(bytes)
                .finalize();
            Fr::from_le_bytes_mod_order(&hash)
        })
        .collect();
    assert_eq!(l.commitment, commit(hashes));
}

#[test]
#[ignore = "full dense two-level KZG tree"]
fn dense_million() {
    let cfg = Config::default();
    let start = std::time::Instant::now();
    let values = (1..=MAX_ACCOUNTS as u64).collect();
    let mut l = Ledger::new(values, &cfg).unwrap();
    println!("dense slots={MAX_ACCOUNTS} build={:?}", start.elapsed());
    let last = MAX_ACCOUNTS - 1;
    let total = l.total_supply();
    l.transfer(last, 1, 17).unwrap();
    assert_eq!(l.total_supply(), total);
    for idx in [1, 1024, last] {
        let proof = l.account_proof(idx).unwrap();
        assert_eq!(proof.new_balance, l.balances[idx]);
        assert!(Ledger::verify_update_proof(
            &l.commitment,
            &proof,
            &l.params
        ));
    }
    assert_eq!(
        l.commitment,
        Ledger::new(l.balances.clone(), &cfg).unwrap().commitment
    );
}

#[test]
fn opening_cache_binds_proof_value_point_and_key() {
    let l = Ledger::new(vec![10, 20, 30, 40], &Config::default()).unwrap();
    let mut proof = l.gen_witness(1).unwrap();
    assert!(l.verify_witness(1, 20, &proof).unwrap());
    let mut copy = l.clone();
    assert!(!copy.verify_witness(1, 21, &proof).unwrap());
    assert!(!copy.verify_witness(2, 20, &proof).unwrap());
    let vk = &mut std::sync::Arc::make_mut(&mut copy.params).kzg_vk;
    vk.beta_h = vk.h;
    assert!(!copy.verify_witness(1, 20, &proof).unwrap());
    proof.random_v = Some(ark_bls12_381::Fr::from(1u64));
    assert!(!l.verify_witness(1, 20, &proof).unwrap());
}
