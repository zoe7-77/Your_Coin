use thiserror::Error;

/// 全局错误类型（可根据实际需求扩展）
/// Global error type (can be extended as needed)
#[derive(Error, Debug)]
#[allow(dead_code)]
pub enum YourCoinError {
    // --- 配置与启动 / Config & Startup ---
    #[error("配置文件错误 (Config file error): {0}")]
    ConfigError(String),

    #[error("配置参数缺失 (Config parameter missing): {0}")]
    ConfigMissing(String),

    // --- 网络 / Network ---
    #[error("P2P网络错误 (P2P network error): {0}")]
    NetworkError(String),

    #[error("RPC错误 (RPC error): {0}")]
    RpcError(String),

    #[error("连接超时 (Connection timeout)")]
    Timeout,

    // --- 存储 / Storage ---
    #[error("数据库错误 (Database error): {0}")]
    StorageError(String),

    #[error("文件读写失败 (File I/O error): {0}")]
    FileIO(String),

    // --- 加密/签名 / Cryptography/Signature ---
    #[error("BLS签名无效 (Invalid BLS signature)")]
    InvalidBlsSignature,

    #[error("BLS聚合签名无效 (Invalid BLS aggregate signature)")]
    InvalidBlsAggregate,

    #[error("VRF无效或不匹配 (Invalid or mismatched VRF)")]
    InvalidVrf,

    #[error("见证验证失败 (Witness verification failed)")]
    InvalidWitness,

    #[error("多项式承诺无效 (Invalid polynomial commitment)")]
    InvalidCommitment,

    // --- 交易/区块 / Transaction/Block ---
    #[error("交易无效 (Invalid transaction): {0}")]
    InvalidTx(String),

    #[error("余额不足 (Insufficient balance)")]
    InsufficientBalance,

    #[error("数值溢出 (Numeric overflow)")]
    Overflow,

    #[error("nonce不匹配 (Nonce mismatch)")]
    InvalidNonce,

    #[error("账号索引无效 (Invalid account index)")]
    InvalidAccount,

    #[error("区块无效 (Invalid block): {0}")]
    InvalidBlock(String),

    #[error("区块重复 (Duplicate block)")]
    DuplicateBlock,

    // --- 归档/IPFS / Archive/IPFS ---
    #[error("归档正文缺失 (Archive content missing): CID={0}")]
    ArchiveMissing(String),

    #[error("序列化错误 (Serialization error): {0}")]
    SerializeError(String),

    // --- 其它通用 / Other Common ---
    #[error("未知错误 (Unknown error): {0}")]
    Unknown(String),
}

pub type Result<T> = std::result::Result<T, YourCoinError>;

// 辅助：将 anyhow::Error 自动转换为你的全局错误
impl From<anyhow::Error> for YourCoinError {
    fn from(e: anyhow::Error) -> Self {
        YourCoinError::Unknown(format!("{:?}", e))
    }
}

// 辅助：快速将std::io::Error等包装为FileIO错误
impl From<std::io::Error> for YourCoinError {
    fn from(e: std::io::Error) -> Self {
        YourCoinError::FileIO(e.to_string())
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<tokio::task::JoinError> for YourCoinError {
    fn from(e: tokio::task::JoinError) -> Self {
        YourCoinError::Unknown(format!("join error: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_display() {
        let e = YourCoinError::InvalidTx("签名不对".into());
        assert_eq!(format!("{}", e), "交易无效 (Invalid transaction): 签名不对");
    }
}
