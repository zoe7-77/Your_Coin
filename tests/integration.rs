use your_coin::{
    bls::BlsKeypair, config::Config, ledger::Ledger, tx::Tx, witness::Witness, Storage,
};

use ark_bls12_381::Bls12_381;
use ark_poly::univariate::DensePolynomial;
use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
use ark_serialize::CanonicalSerialize;
use rand::thread_rng;
use std::borrow::Cow;
use std::sync::{Arc, RwLock};
use tempfile::NamedTempFile;
use your_coin::{
    block::{aggregate_block_signatures, elect_proposer, BlockHeader},
    bls::{BlsAggSignature, BlsSignature},
    vrf::{calc_threshold, VrfKeypair},
};

#[test]
#[ignore]
fn test_end_to_end_transfer_and_archive() {
    // 1. 创建配置和初始账本
    let mut cfg = Config::default();
    let alice_kp = BlsKeypair::generate().expect("test");
    let bob_kp = BlsKeypair::generate().expect("test");
    cfg.initial_balances = vec![
        (hex::encode(alice_kp.public_bytes()), 1000),
        (hex::encode(bob_kp.public_bytes()), 500),
    ];

    let ledger = Arc::new(RwLock::new(Ledger::new(vec![1000, 500], &cfg).unwrap()));

    // 2. Alice -> Bob 转账100
    let amt = 100u64;
    let from_idx = 0;
    let to_idx = 1;

    // 2.1 Alice生成自己账户旧见证
    let pi_in = {
        let led = ledger.read().unwrap();
        let proof = led.gen_witness(from_idx).unwrap();
        Witness::from_proof(&proof, from_idx)
            .unwrap()
            .to_bytes()
            .unwrap()
    };

    // 2.2 预演新余额，生成新见证
    let mut tmp_bal = ledger.read().unwrap().balances.clone();
    tmp_bal[from_idx] -= amt;
    tmp_bal[to_idx] += amt;
    let tmp_ledger = Ledger::new(tmp_bal.clone(), &cfg).unwrap();
    let out_from =
        Witness::from_proof(&tmp_ledger.gen_witness(from_idx).unwrap(), from_idx).unwrap();
    let out_to = Witness::from_proof(&tmp_ledger.gen_witness(to_idx).unwrap(), to_idx).unwrap();

    // 2.3 构造并签名交易
    let tx = Tx::new(
        &ledger.read().unwrap(),
        from_idx,
        to_idx,
        amt,
        0,
        pi_in.clone(),
        out_from,
        out_to,
        &alice_kp,
    )
    .unwrap();

    // 2.4 验证签名与见证（模拟链上校验）
    {
        let led = ledger.read().unwrap();
        assert!(tx.verify(&led).is_ok());
    }

    // 3. 执行交易，更新账本
    {
        let mut led = ledger.write().unwrap();
        led.nonces[from_idx].fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        led.transfer(from_idx, to_idx, amt).unwrap();
    }

    // 4. 区块归档（假设用内存mock Archive）
    // 这里简单模拟，不必真接入IPFS
    let tx_bin = bincode::serialize(&tx).unwrap();
    let fake_cid = your_coin::utils::blake2b32(&tx_bin).unwrap();

    println!(
        "End2End OK! Alice: {}, Bob: {}, CID: {}",
        ledger.read().unwrap().balances[0],
        ledger.read().unwrap().balances[1],
        hex::encode(fake_cid)
    );
}

#[test]
fn test_vrf_proposer_and_agg_sig() {
    let vrf_keys = vec![
        VrfKeypair::from_sk(&[1u8; 32]).unwrap(),
        VrfKeypair::from_sk(&[2u8; 32]).unwrap(),
        VrfKeypair::from_sk(&[3u8; 32]).unwrap(),
    ];
    let threshold = calc_threshold(0.5);
    let stakes = vec![1u64, 0, 0];
    let (winner, proof) = elect_proposer(&vrf_keys, &stakes, 1, threshold).expect("no proposer");
    assert_eq!(winner, 0);

    let bls_keys: Vec<_> = (0..3).map(|_| BlsKeypair::generate().expect("t")).collect();
    let mut header = BlockHeader {
        round: 1,
        proposer: winner,
        vrf_proof: proof.proof.clone(),
        agg_sig: vec![],
        signers: vec![0, 1, 2],
    };
    let bytes = bincode::serialize(&header).unwrap();
    let agg = aggregate_block_signatures(&bls_keys, &bytes).expect("agg fail");
    header.agg_sig = agg.to_bytes().to_vec();
    let pks: Vec<_> = bls_keys.iter().map(|k| k.public).collect();
    assert!(your_coin::block::verify_block_header(&header, &pks, (pks.len() * 2) / 3).is_ok());
}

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
fn test_block_verify_reject_bad_signers() {
    // prepare keys
    let bls_keys: Vec<_> = (0..2).map(|_| BlsKeypair::generate().expect("t")).collect();
    let pks: Vec<_> = bls_keys.iter().map(|k| k.public).collect();

    // duplicate signer
    let mut header = BlockHeader {
        round: 1,
        proposer: 0,
        vrf_proof: vec![],
        agg_sig: vec![],
        signers: vec![0, 0],
    };
    let bytes = bincode::serialize(&header).unwrap();
    let agg =
        aggregate_block_signatures(&[bls_keys[0].clone(), bls_keys[0].clone()], &bytes).unwrap();
    header.agg_sig = agg.to_bytes().to_vec();
    assert!(your_coin::block::verify_block_header(&header, &pks, (pks.len() * 2) / 3).is_err());

    // unknown signer index
    let mut header2 = BlockHeader {
        round: 1,
        proposer: 0,
        vrf_proof: vec![],
        agg_sig: vec![],
        signers: vec![0, 3],
    };
    let bytes2 = bincode::serialize(&header2).unwrap();
    let agg2 = aggregate_block_signatures(&[bls_keys[0].clone()], &bytes2).unwrap();
    header2.agg_sig = agg2.to_bytes().to_vec();
    assert!(your_coin::block::verify_block_header(&header2, &pks, (pks.len() * 2) / 3).is_err());

    // signer index does not match actual signer
    let mut header3 = BlockHeader {
        round: 1,
        proposer: 0,
        vrf_proof: vec![],
        agg_sig: vec![],
        signers: vec![1],
    };
    let bytes3 = bincode::serialize(&header3).unwrap();
    let sig3 = BlsSignature::sign(&bls_keys[0].secret, &bytes3, your_coin::bls::DST_BLOCK_SIG);
    let agg3 = BlsAggSignature::aggregate(&[sig3]).unwrap();
    header3.agg_sig = agg3.to_bytes().to_vec();
    assert!(your_coin::block::verify_block_header(&header3, &pks, (pks.len() * 2) / 3).is_err());
}

#[test]
fn test_storage_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::open(dir.path()).unwrap();
    let (mut cfg, _tmp) = gen_temp_config();
    cfg.initial_balances.truncate(2);
    cfg.initial_balances[0].1 = 10;
    cfg.initial_balances[1].1 = 20;
    let mut ledger = Ledger::new_with_store(vec![10u64, 20], Some(&store), &cfg).unwrap();
    ledger.transfer(0, 1, 10).unwrap();
    store.save_accounts(&ledger).unwrap();
    store.append_cid("cidtest").unwrap();
    let ledger2 = Ledger::new_with_store(vec![0, 0], Some(&store), &cfg).unwrap();
    assert_eq!(ledger2.balances[1], 30);
    let cids = store.list_cids().unwrap();
    assert_eq!(cids, vec!["cidtest".to_string()]);
}
