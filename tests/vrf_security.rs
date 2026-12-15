use your_coin::vrf::{
    calc_threshold, prove_with_context, verify_with_context, VrfKeypair, VrfReplayDetector,
};

#[test]
fn test_context_binding_changes_output() {
    let key = VrfKeypair::generate().unwrap();
    let pf1 = prove_with_context(&key, 1, b"ctx1").unwrap();
    let pf2 = prove_with_context(&key, 1, b"ctx2").unwrap();
    assert_ne!(pf1.output, pf2.output);
    let out = verify_with_context(&key.pk, 1, b"ctx1", &pf1.proof).unwrap();
    assert_eq!(pf1.output, out);
}

#[test]
fn test_vrf_random_distribution() {
    // Use reproducible public test inputs. A fresh random key occasionally
    // gives a bin outside the tolerance even for a uniform distribution.
    let key = VrfKeypair::from_sk(&[7; 32]).unwrap();
    let mut counts = [0u32; 16];
    for i in 0..6400u64 {
        let pf = prove_with_context(&key, i, b"test").unwrap();
        counts[(pf.output[0] >> 4) as usize] += 1;
    }
    let total: u32 = counts.iter().sum();
    let mean = total as f32 / 16.0;
    for c in counts.iter() {
        let diff = (*c as f32 - mean).abs();
        assert!(diff / mean < 0.3);
    }
}

#[test]
fn test_vrf_replay_detector() {
    let key = VrfKeypair::generate().unwrap();
    let pf1 = prove_with_context(&key, 1, b"ctx").unwrap();
    let pf2 = prove_with_context(&key, 2, b"ctx").unwrap();
    let pf3 = prove_with_context(&key, 3, b"ctx").unwrap();
    let det = VrfReplayDetector::with_capacity(2);

    assert!(det.check_and_add(&pf1.proof));
    assert!(!det.check_and_add(&pf1.proof));

    assert!(det.check_and_add(&pf2.proof));
    assert!(!det.check_and_add(&pf2.proof));
    // pf1 still present since capacity not exceeded
    assert!(!det.check_and_add(&pf1.proof));

    // Adding a third proof should evict pf1 (the oldest)
    assert!(det.check_and_add(&pf3.proof));
    assert!(det.check_and_add(&pf1.proof)); // pf1 was evicted
    assert!(!det.check_and_add(&pf3.proof));
}

#[test]
fn test_calc_threshold_nan_returns_zero() {
    assert_eq!(calc_threshold(f64::NAN), 0);
}
