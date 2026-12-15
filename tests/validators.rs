use your_coin::{
    bls::BlsSignature, consensus::apply_batch, tx::GovProposal, validators::*, vrf::VrfKeypair,
    BlsKeypair, Config, Ledger, Tx,
};

#[test]
fn admission_rotation_double_vote_and_unbond() {
    let keys: Vec<_> = (0..4).map(|_| BlsKeypair::generate().unwrap()).collect();
    let vrfs: Vec<_> = keys
        .iter()
        .map(|k| VrfKeypair::for_validator(k).unwrap())
        .collect();
    let mut cfg = Config::default();
    cfg.initial_balances.truncate(1);
    cfg.initial_balances
        .extend(keys.iter().map(|k| (hex::encode(k.public_bytes()), 100)));
    cfg.initial_stakes = vec![(1, 20), (2, 20), (3, 20)];
    cfg.validator_vrf_keys = vrfs[..3].iter().map(|v| hex::encode(&v.pk)).collect();
    let id = cfg.genesis_id();
    let mut l = Ledger::new_with_store(
        cfg.initial_balances.iter().map(|x| x.1).collect(),
        None,
        &cfg,
    )
    .unwrap();
    let total = l.total_supply();
    let action = |nonce, op| Tx::Validator(Action::new(id, 4, nonce, op, &keys[3]));
    let bond = action(
        0,
        Operation::Bond {
            amount: 20,
            key: vrfs[3].pk.clone(),
            proof: your_coin::prove_with_context(&vrfs[3], 4, &id)
                .unwrap()
                .proof,
        },
    );
    assert!(bond.verify(&l).is_err());
    for (i, k) in keys.iter().take(3).enumerate() {
        assert_eq!(
            apply_batch(
                &mut l,
                &[Tx::Gov(GovProposal::new(
                    id,
                    i + 1,
                    "admit_validator 4".into(),
                    k
                ))]
            )
            .len(),
            1
        );
    }
    assert_eq!(apply_batch(&mut l, &[bond.clone(), bond]).len(), 1);
    assert_eq!(l.balances[4], 80);
    assert!(!l.chain.registry.committee.contains(&4));
    l.chain.registry.advance(EPOCH, &[1]).unwrap();
    assert!(l.chain.registry.committee.contains(&4));
    l.set_current_round(EPOCH + 1);
    let ids = [[1; 32], [2; 32]];
    let mut proof = Evidence {
        account: 1,
        height: EPOCH + 1,
        view: 9,
        commit: true,
        ids,
        signatures: ids.map(|x| {
            BlsSignature::sign(
                &keys[0].secret,
                &vote_bytes(&keys[0].public, &id, EPOCH + 1, 9, &x),
                COMMIT,
            )
            .to_bytes()
            .to_vec()
        }),
    };
    proof.commit = false;
    assert!(proof.verify(&l).is_err());
    proof.commit = true;
    assert_eq!(
        apply_batch(
            &mut l,
            &[
                Tx::Evidence(proof.clone()),
                Tx::Evidence(proof),
                action(1, Operation::Exit)
            ]
        )
        .len(),
        2
    );
    assert_eq!(l.stakes[1], 10);
    let withdraw = action(2, Operation::Withdraw);
    assert!(withdraw.verify(&l).is_err());
    for i in 2..=4 {
        l.set_current_round(i * EPOCH);
        l.chain.registry.advance(i * EPOCH, &[2]).unwrap();
    }
    assert!(!l.chain.registry.committee.contains(&4));
    assert!(!l.chain.registry.committee.contains(&1));
    assert_eq!(apply_batch(&mut l, &[withdraw]).len(), 1);
    assert_eq!(l.balances[4], 100);
    assert_eq!(l.total_supply(), total);
}

#[test]
fn election_is_reproducible_and_seed_sensitive() {
    let mut a = Registry::default();
    for i in 1..=100 {
        a.keys.insert(i, vec![i as u8]);
    }
    let mut b = a.clone();
    let mut c = a.clone();
    a.advance(EPOCH, &[0]).unwrap();
    b.advance(EPOCH, &[0]).unwrap();
    c.advance(EPOCH, &[1]).unwrap();
    assert_eq!(a.committee.len(), LIMIT);
    assert_eq!(a.committee, b.committee);
    assert_ne!(a.committee, c.committee);
}
