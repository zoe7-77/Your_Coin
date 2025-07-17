use lru::LruCache;
use std::num::NonZeroUsize;

use ark_bls12_381::Bls12_381;
use ark_poly_commit::kzg10::Commitment;
use ark_serialize::CanonicalSerialize;

use crate::error::{Result, YourCoinError};
use crate::{Ledger, Witness};

/// 缓存账户见证，按需刷新
pub struct WitnessCache {
    cache: LruCache<usize, (Witness, Vec<u8>)>,
}

impl WitnessCache {
    /// 新建空缓存
    pub fn new() -> Self {
        // Keep last 1024 entries by default
        Self {
            cache: LruCache::new(NonZeroUsize::new(1024).expect("cache size > 0")),
        }
    }

    fn commit_bytes(commit: &Commitment<Bls12_381>) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        commit
            .serialize_uncompressed(&mut out)
            .map_err(|e| YourCoinError::SerializeError(e.to_string()))?;
        Ok(out)
    }

    /// 获取给定账户的最新见证，如缓存已过期则重新生成
    pub fn get(&mut self, ledger: &Ledger, idx: usize) -> Result<Witness> {
        let curr = Self::commit_bytes(&ledger.commitment)?;
        if let Some((w, root)) = self.cache.get(&idx) {
            if *root == curr {
                return Ok(w.clone());
            }
        }
        let proof = ledger.gen_witness(idx)?;
        let w = Witness::from_proof(&proof, idx)?;
        self.cache.put(idx, (w.clone(), curr));
        Ok(w)
    }
}

impl Default for WitnessCache {
    fn default() -> Self {
        Self::new()
    }
}
