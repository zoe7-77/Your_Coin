use lru::LruCache;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use vrf::openssl::{CipherSuite, ECVRF};
use vrf::VRF;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// VRF 密钥对结构
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct VrfKeypair {
    pub sk: Vec<u8>,
    pub pk: Vec<u8>,
}

impl VrfKeypair {
    /// Stable per-validator subkey. Only the compressed public key belongs in genesis.
    pub fn for_validator(key: &crate::BlsKeypair) -> crate::error::Result<Self> {
        use sha2::{Digest, Sha256};
        let secret = zeroize::Zeroizing::new(key.secret_bytes());
        let seed = zeroize::Zeroizing::new(<[u8; 32]>::from(
            Sha256::new()
                .chain_update(b"YourCoin/P256/validator/v1")
                .chain_update(secret.as_slice())
                .finalize(),
        ));
        Self::from_sk(seed.as_slice())
    }

    /// 随机生成密钥对
    pub fn generate() -> crate::error::Result<Self> {
        use rand::RngCore;
        let mut vrf = ECVRF::from_suite(CipherSuite::P256_SHA256_TAI)
            .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
        let mut sk = [0u8; 32];
        OsRng.fill_bytes(&mut sk);
        let pk = vrf
            .derive_public_key(&sk)
            .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
        Ok(VrfKeypair {
            sk: sk.to_vec(),
            pk,
        })
    }
    /// 从私钥恢复
    pub fn from_sk(sk: &[u8]) -> crate::error::Result<Self> {
        let mut vrf = ECVRF::from_suite(CipherSuite::P256_SHA256_TAI)
            .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
        let pk = vrf
            .derive_public_key(sk)
            .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
        Ok(VrfKeypair {
            sk: sk.to_vec(),
            pk,
        })
    }
}

/// VRF 签名与验证流程
pub struct VrfProof {
    pub proof: Vec<u8>,
    pub output: Vec<u8>,
}

pub fn prove(vrf_key: &VrfKeypair, msg: &[u8]) -> crate::error::Result<VrfProof> {
    let mut vrf = ECVRF::from_suite(CipherSuite::P256_SHA256_TAI)
        .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
    let proof = vrf
        .prove(&vrf_key.sk, msg)
        .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
    let output = vrf
        .proof_to_hash(&proof)
        .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
    Ok(VrfProof { proof, output })
}

pub fn verify(pk: &[u8], msg: &[u8], proof: &[u8]) -> crate::error::Result<Vec<u8>> {
    let mut vrf = ECVRF::from_suite(CipherSuite::P256_SHA256_TAI)
        .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))?;
    vrf.verify(pk, proof, msg)
        .map_err(|e| crate::error::YourCoinError::Unknown(format!("{e:?}")))
}

/// 在消息中加入轮次和额外上下文再签名，防止重放
pub fn prove_with_context(
    vrf_key: &VrfKeypair,
    round: u64,
    ctx: &[u8],
) -> crate::error::Result<VrfProof> {
    let mut msg = round.to_le_bytes().to_vec();
    msg.extend_from_slice(ctx);
    prove(vrf_key, &msg)
}

/// 按相同规则验证带上下文的 VRF proof
pub fn verify_with_context(
    pk: &[u8],
    round: u64,
    ctx: &[u8],
    proof: &[u8],
) -> crate::error::Result<Vec<u8>> {
    let mut msg = round.to_le_bytes().to_vec();
    msg.extend_from_slice(ctx);
    verify(pk, &msg, proof)
}

/// 简单的 VRF 重放检测缓存
#[derive(Clone)]
pub struct VrfReplayDetector {
    cache: Arc<Mutex<LruCache<Vec<u8>, ()>>>,
    persist: Option<PathBuf>,
}

impl VrfReplayDetector {
    /// Create a detector with a fixed capacity
    pub fn with_capacity(cap: usize) -> Self {
        let cap = cap.max(1); // avoid zero sized cache
        let size = NonZeroUsize::new(cap).expect("cache size must be non-zero");
        Self {
            cache: Arc::new(Mutex::new(LruCache::new(size))),
            persist: None,
        }
    }

    pub fn with_persistence<P: AsRef<Path>>(cap: usize, path: P) -> Self {
        let mut det = Self::with_capacity(cap);
        det.persist = Some(path.as_ref().to_path_buf());
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(keys) = bincode::deserialize::<Vec<Vec<u8>>>(&bytes) {
                if let Ok(mut cache) = det.cache.lock() {
                    for k in keys {
                        cache.put(k, ());
                    }
                }
            }
        }
        det
    }

    pub fn new() -> Self {
        Self::with_capacity(1024)
    }

    fn persist(&self) {
        if let Some(path) = &self.persist {
            if let Ok(cache) = self.cache.lock() {
                let keys: Vec<Vec<u8>> = cache.iter().map(|(k, _)| k.clone()).collect();
                if let Ok(bytes) = bincode::serialize(&keys) {
                    let _ = std::fs::write(path, bytes);
                }
            }
        }
    }

    /// 返回 true 表示此前未见过该 proof
    pub fn check_and_add(&self, proof: &[u8]) -> bool {
        let key = proof.to_vec();
        let mut cache = match self.cache.lock() {
            Ok(c) => c,
            Err(_) => return false,
        };
        let existed = cache.contains(&key);
        if !existed {
            cache.put(key, ());
        }
        drop(cache);
        if !existed {
            self.persist();
        }
        !existed
    }
}

impl Default for VrfReplayDetector {
    fn default() -> Self {
        Self::new()
    }
}

/// VRF抽签判断，输入output，返回是否中签（概率 p = threshold / 2^len）
pub fn check_lottery(output: &[u8], threshold: u128) -> bool {
    // output为VRF输出，可取前16字节视为大数，与阈值比较
    if output.len() < 16 {
        return false;
    }
    let mut arr = [0u8; 16];
    arr.copy_from_slice(&output[..16]);
    let val = u128::from_be_bytes(arr);
    val < threshold
}

// 示例: 假设2^128为全区间，threshold越小，中签概率越低
pub fn calc_threshold(prob: f64) -> u128 {
    if prob.is_nan() {
        return 0;
    }

    let p = prob.clamp(0.0, 1.0);
    if p == 1.0 {
        return u128::MAX;
    } else if p == 0.0 {
        return 0;
    }

    let bits = p.to_bits();
    let mut exp = ((bits >> 52) & 0x7ff) as i32;
    let mut mant = bits & 0x000f_ffff_ffff_ffff;

    if exp == 0 {
        // subnormal numbers
        exp = 1 - 1023;
    } else {
        mant |= 1u64 << 52;
        exp -= 1023;
    }

    // value = mant * 2^(exp-52)
    let shift = exp - 52 + 128;
    if shift >= 0 {
        if shift >= 128 {
            u128::MAX
        } else {
            (mant as u128) << shift
        }
    } else if -shift >= 128 {
        0
    } else {
        (mant as u128) >> (-shift)
    }
}

// =========== 单元测试 ===============
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vrf_prove_verify_lottery() {
        let key = VrfKeypair::generate().unwrap();
        let msg = b"test message";
        let VrfProof { proof, output } = prove(&key, msg).unwrap();
        // 验证
        let out2 = verify(&key.pk, msg, &proof).unwrap();
        assert_eq!(output, out2);

        // 抽签：概率5%
        let threshold = calc_threshold(0.05);
        let won = check_lottery(&output, threshold);
        println!("[VRF抽签] output: {:x?}, won: {}", output, won);
    }

    #[test]
    fn test_calc_threshold_boundaries() {
        assert_eq!(calc_threshold(-1.0), 0);
        assert_eq!(calc_threshold(0.0), 0);
        assert_eq!(calc_threshold(1.0), u128::MAX);
        assert_eq!(calc_threshold(2.0), u128::MAX);
        assert_eq!(calc_threshold(0.5), 1u128 << 127);

        let near_one = calc_threshold(1.0 - f64::EPSILON);
        let expected = u128::MAX - (1u128 << 76) + 1;
        assert_eq!(near_one, expected);
    }
}
