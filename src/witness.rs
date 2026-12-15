use crate::error::{Result, YourCoinError};
use ark_bls12_381::Bls12_381;
use ark_poly_commit::kzg10::Proof;
use ark_serialize::{CanonicalDeserialize, CanonicalSerialize};
use bincode::Options;
use serde::{Deserialize, Serialize};

/// 见证结构体（简单包装KZG Proof，便于序列化和扩展）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Witness {
    pub proof: Vec<u8>,     // bincode序列化后的KZG Proof
    pub account_idx: usize, // 证明的是哪个账户
}

impl Witness {
    /// 从Proof对象构建见证
    pub fn from_proof(proof: &Proof<Bls12_381>, account_idx: usize) -> Result<Self> {
        let mut proof_bytes = Vec::new();
        proof
            .serialize_uncompressed(&mut proof_bytes)
            .map_err(|e| YourCoinError::SerializeError(e.to_string()))?;
        Ok(Witness {
            proof: proof_bytes,
            account_idx,
        })
    }

    /// 反序列化还原Proof对象
    #[allow(dead_code)]
    pub fn to_proof(&self) -> Result<Proof<Bls12_381>> {
        let mut bytes = self.proof.as_slice();
        let proof = Proof::deserialize_uncompressed(&mut bytes)
            .map_err(|_| YourCoinError::InvalidWitness)?;
        if !bytes.is_empty() || proof.random_v.is_some() {
            return Err(YourCoinError::InvalidWitness);
        }
        // Some encodings of the point at infinity deserialize to the same
        // point. Only the canonical encoding may enter a signed block body.
        if Self::from_proof(&proof, self.account_idx)?.proof != self.proof {
            return Err(YourCoinError::InvalidWitness);
        }
        Ok(proof)
    }

    /// 网络传输：编码为字节
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        bincode::serialize(self).map_err(|e| YourCoinError::SerializeError(e.to_string()))
    }

    /// 网络接收：字节转见证
    #[allow(dead_code)]
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(1024)
            .reject_trailing_bytes()
            .deserialize(bytes)
            .map_err(|_| YourCoinError::InvalidWitness)
    }
}

// === 多账户见证批量结构体（如需） ===
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WitnessBatch {
    pub witnesses: Vec<Witness>,
}

impl WitnessBatch {
    #[allow(dead_code)]
    pub fn new(ws: Vec<Witness>) -> Self {
        WitnessBatch { witnesses: ws }
    }

    #[allow(dead_code)]
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        bincode::serialize(self).map_err(|e| YourCoinError::SerializeError(e.to_string()))
    }

    #[allow(dead_code)]
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(1024)
            .reject_trailing_bytes()
            .deserialize(bytes)
            .map_err(|_| YourCoinError::InvalidWitness)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ark_bls12_381::Bls12_381;
    use ark_poly_commit::kzg10::Proof;

    #[test]
    fn test_witness_serialize() {
        // 构造一个空proof，只为测试序列化
        let dummy = Proof::<Bls12_381> {
            w: Default::default(),
            random_v: None,
        };
        let w = Witness::from_proof(&dummy, 2).unwrap();
        let bytes = w.to_bytes().unwrap();
        let w2 = Witness::from_bytes(&bytes).unwrap();
        assert_eq!(w.account_idx, w2.account_idx);
        let p2 = w2.to_proof().unwrap();
        assert_eq!(dummy.w, p2.w);
    }

    #[test]
    fn test_batch() {
        let dummy = Proof::<Bls12_381> {
            w: Default::default(),
            random_v: None,
        };
        let ws = vec![
            Witness::from_proof(&dummy, 1).unwrap(),
            Witness::from_proof(&dummy, 2).unwrap(),
        ];
        let batch = WitnessBatch::new(ws);
        let bytes = batch.to_bytes().unwrap();
        let batch2 = WitnessBatch::from_bytes(&bytes).unwrap();
        assert_eq!(batch.witnesses.len(), batch2.witnesses.len());
    }
}
