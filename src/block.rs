use crate::bls::{BlsAggSignature, BlsKeypair, BlsSignature};
use crate::vrf::{check_lottery, prove, VrfKeypair, VrfProof};
use blst::min_pk::PublicKey;
use serde::{Deserialize, Serialize};

/// Upper bound for aggregated signers per block
/// Increase this to allow larger committees
const MAX_SIGNERS: usize = 4096;

#[derive(Debug)]
pub enum BlockVerifyError {
    DuplicateSigner,
    UnknownSigner,
    TooManySigners,
    AggSig,
    Serialize,
    NotEnoughSigners,
}

/// 区块头，只保存本实验需要的字段
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockHeader {
    pub round: u64,
    pub proposer: usize,
    pub vrf_proof: Vec<u8>,
    pub agg_sig: Vec<u8>,
    pub signers: Vec<usize>,
}

/// 运行VRF抽签，返回中签者索引及证明
pub fn elect_proposer(
    keys: &[VrfKeypair],
    stakes: &[u64],
    round: u64,
    threshold: u128,
) -> Option<(usize, VrfProof)> {
    let msg = round.to_le_bytes();
    for (i, kp) in keys.iter().enumerate() {
        if stakes.get(i).copied().unwrap_or(0) == 0 {
            continue;
        }
        if let Ok(pf) = prove(kp, &msg) {
            if check_lottery(&pf.output, threshold) {
                return Some((i, pf));
            }
        }
    }
    None
}

/// 聚合多节点对同一消息的BLS签名
pub fn aggregate_block_signatures(signers: &[BlsKeypair], msg: &[u8]) -> Option<BlsAggSignature> {
    let sigs: Vec<BlsSignature> = signers
        .iter()
        .map(|k| BlsSignature::sign(&k.secret, msg, crate::bls::DST_BLOCK_SIG))
        .collect();
    BlsAggSignature::aggregate(&sigs)
}

/// 验证区块头中的聚合签名和签名者列表
pub fn verify_block_header(
    header: &BlockHeader,
    all_pks: &[PublicKey],
    min_signers: usize,
) -> Result<(), BlockVerifyError> {
    if header.signers.len() > MAX_SIGNERS {
        return Err(BlockVerifyError::TooManySigners);
    }
    // 检查签名者索引是否唯一且有效
    let mut seen = std::collections::HashSet::new();
    let mut signer_pks = Vec::new();
    for &idx in &header.signers {
        if idx >= all_pks.len() {
            return Err(BlockVerifyError::UnknownSigner);
        }
        if !seen.insert(idx) {
            return Err(BlockVerifyError::DuplicateSigner);
        }
        signer_pks.push(all_pks[idx]);
    }

    let agg = BlsAggSignature::from_bytes(&header.agg_sig).ok_or(BlockVerifyError::AggSig)?;

    let mut hdr = header.clone();
    hdr.agg_sig.clear();
    let msg = bincode::serialize(&hdr).map_err(|_| BlockVerifyError::Serialize)?;

    if header.signers.len() < min_signers {
        return Err(BlockVerifyError::NotEnoughSigners);
    }
    if agg.verify(&signer_pks, &msg, crate::bls::DST_BLOCK_SIG) {
        Ok(())
    } else {
        Err(BlockVerifyError::AggSig)
    }
}
