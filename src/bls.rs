// src/bls.rs

use crate::error::YourCoinError;
use blst::min_pk::{AggregateSignature, PublicKey, SecretKey, Signature};
use log;
use rand::{thread_rng, RngCore};
use std::{
    fmt, fs,
    io::{self, Read},
    path::Path,
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const SECRET_KEY_LEN: usize = 32;
pub const PUBLIC_KEY_LEN: usize = 48;
pub const SIGNATURE_LEN: usize = 96;
pub const DST_TX_SIG: &[u8] = b"YourCoin:TxSig";
pub const DST_BLOCK_SIG: &[u8] = b"YourCoin:BlockSig";
pub const DST_GOV_SIG: &[u8] = b"YourCoin:GovSig";
const ARGON2_M_COST: u32 = 64 * 1024; // 64 MiB

fn write_secret(path: &Path, data: &[u8], exclusive: bool) -> io::Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.create(true).create_new(exclusive).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.set_len(0)?;
    file.write_all(data)?;
    file.sync_all()
}

/// BLS12-381 秘钥对
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct BlsKeypair {
    pub secret: SecretKey,
    #[zeroize(skip)]
    pub public: PublicKey,
}

impl BlsKeypair {
    /// 随机生成一对 BLS 密钥对
    pub fn generate() -> Result<Self, YourCoinError> {
        use rand::rngs::OsRng;
        let mut ikm = [0u8; SECRET_KEY_LEN];
        OsRng.fill_bytes(&mut ikm);
        let secret = SecretKey::key_gen(&ikm, &[])
            .map_err(|_| YourCoinError::Unknown("bls key_gen failed".into()))?;
        ikm.zeroize();
        let public = secret.sk_to_pk();
        Ok(BlsKeypair { secret, public })
    }

    /// 从现有私钥字节（32字节）创建
    #[allow(dead_code)]
    pub fn from_bytes(sk_bytes: &[u8]) -> Result<Self, YourCoinError> {
        let secret = SecretKey::from_bytes(sk_bytes)
            .map_err(|_| YourCoinError::InvalidTx("invalid secret".into()))?;
        let public = secret.sk_to_pk();
        Ok(BlsKeypair { secret, public })
    }

    /// 导出私钥字节
    pub fn secret_bytes(&self) -> [u8; SECRET_KEY_LEN] {
        self.secret.to_bytes()
    }

    /// 导出公钥字节
    pub fn public_bytes(&self) -> [u8; PUBLIC_KEY_LEN] {
        self.public.to_bytes()
    }

    /// 从公钥字节反序列化
    #[allow(dead_code)]
    pub fn public_from_bytes(bytes: &[u8]) -> Option<PublicKey> {
        PublicKey::from_bytes(bytes).ok()
    }

    /// 从十六进制文件加载私钥
    pub fn load_from_hex_file<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let mut s = Zeroizing::new(String::new());
        fs::File::open(&path)?.read_to_string(&mut s)?;
        let bytes = Zeroizing::new(
            hex::decode(s.trim()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
        );
        if bytes.len() != SECRET_KEY_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid key length",
            ));
        }
        BlsKeypair::from_bytes(&bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid secret key"))
    }

    /// 将私钥保存为十六进制文件
    pub fn save_to_hex_file<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        log::warn!("save_to_hex_file is insecure: key stored unencrypted");
        let hex_str = Zeroizing::new(hex::encode(&*Zeroizing::new(self.secret_bytes())));
        write_secret(path.as_ref(), hex_str.as_bytes(), false)
    }

    /// Create a new encrypted backup. Never overwrite an existing file.
    pub fn save_to_encrypted_file<P: AsRef<Path>>(
        &self,
        path: P,
        password: &str,
    ) -> io::Result<()> {
        use argon2::{Algorithm, Argon2, Params, Version};
        use chacha20poly1305::{
            aead::{Aead, KeyInit, Payload},
            ChaCha20Poly1305, Key, Nonce,
        };
        use rand::RngCore;

        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        thread_rng().fill_bytes(&mut salt);
        thread_rng().fill_bytes(&mut nonce);

        let params = Params::new(ARGON2_M_COST, 3, 1, Some(32))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut key = Zeroizing::new([0u8; 32]);
        argon2
            .hash_password_into(password.as_bytes(), &salt, &mut *key)
            .map_err(|_| io::Error::other("kdf failed"))?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: Zeroizing::new(self.secret_bytes()).as_ref(),
                    aad: self.public_bytes().as_ref(),
                },
            )
            .map_err(|_| io::Error::other("encrypt failed"))?;

        let mut out = Vec::new();
        out.extend_from_slice(&salt);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&self.public_bytes());
        out.extend_from_slice(&ciphertext);
        key.zeroize();
        write_secret(path.as_ref(), hex::encode(out).as_bytes(), true)
    }

    /// 从加密文件加载私钥
    pub fn load_from_encrypted_file<P: AsRef<Path>>(path: P, password: &str) -> io::Result<Self> {
        use argon2::{Algorithm, Argon2, Params, Version};
        use chacha20poly1305::{
            aead::{Aead, KeyInit, Payload},
            ChaCha20Poly1305, Key, Nonce,
        };

        let mut s = Zeroizing::new(String::new());
        fs::File::open(&path)?.read_to_string(&mut s)?;
        let bytes = Zeroizing::new(
            hex::decode(s.trim()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
        );
        if bytes.len() < 28 + PUBLIC_KEY_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "ciphertext too short",
            ));
        }
        let (salt, rest) = bytes.split_at(16);
        let (nonce, rest) = rest.split_at(12);
        let (aad, ct) = rest.split_at(PUBLIC_KEY_LEN);
        let params = Params::new(ARGON2_M_COST, 3, 1, Some(32))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut key = Zeroizing::new([0u8; 32]);
        argon2
            .hash_password_into(password.as_bytes(), salt, &mut *key)
            .map_err(|_| io::Error::other("kdf failed"))?;
        let cipher = ChaCha20Poly1305::new(Key::from_slice(key.as_ref()));
        let pt = Zeroizing::new(
            cipher
                .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad })
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "decrypt failed"))?,
        );
        if pt.len() != SECRET_KEY_LEN {
            key.zeroize();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid key length",
            ));
        }
        key.zeroize();
        BlsKeypair::from_bytes(&pt)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid secret key"))
    }
}

/// BLS 签名操作
#[derive(Clone)]
pub struct BlsSignature {
    sig: Signature,
}

impl BlsSignature {
    /// 对任意消息签名（消息可任意字节）
    pub fn sign(sk: &SecretKey, msg: &[u8], dst: &[u8]) -> Self {
        let sig = sk.sign(msg, dst, &[]);
        Self { sig }
    }

    /// 验证单个签名
    #[allow(dead_code)]
    pub fn verify(&self, pk: &PublicKey, msg: &[u8], dst: &[u8]) -> bool {
        self.sig.verify(true, msg, dst, &[], pk, true) == blst::BLST_ERROR::BLST_SUCCESS
    }

    /// 签名序列化
    pub fn to_bytes(&self) -> [u8; SIGNATURE_LEN] {
        self.sig.to_bytes()
    }

    /// 签名反序列化
    #[allow(dead_code)]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        // A receipt hashes the wire signature. Accept only its canonical encoding.
        let sig = Signature::from_bytes(bytes).ok()?;
        (sig.to_bytes() == bytes).then_some(Self { sig })
    }
}

/// BLS 聚合签名
pub struct BlsAggSignature {
    agg_sig: Signature,
}

impl BlsAggSignature {
    /// 多签名聚合（所有签名者签相同消息）
    #[allow(dead_code)]
    pub fn aggregate(sigs: &[BlsSignature]) -> Option<Self> {
        let blst_sigs: Vec<_> = sigs.iter().map(|s| &s.sig).collect();
        let agg = AggregateSignature::aggregate(&blst_sigs, true).ok()?;
        Some(Self {
            agg_sig: agg.to_signature(),
        })
    }

    /// 验证聚合签名（所有人签相同消息）
    #[allow(dead_code)]
    pub fn verify(&self, pks: &[PublicKey], msg: &[u8], dst: &[u8]) -> bool {
        let pk_refs: Vec<_> = pks.iter().collect();
        // Use fast verification when all signers sign the same message
        self.agg_sig.fast_aggregate_verify(true, msg, dst, &pk_refs)
            == blst::BLST_ERROR::BLST_SUCCESS
    }

    /// 序列化
    pub fn to_bytes(&self) -> [u8; SIGNATURE_LEN] {
        self.agg_sig.to_bytes()
    }

    /// 反序列化
    #[allow(dead_code)]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Signature::from_bytes(bytes)
            .ok()
            .map(|sig| Self { agg_sig: sig })
    }
}

// 打印支持
impl fmt::Debug for BlsKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "BlsKeypair {{ secret: REDACTED, public: {} }}",
            hex::encode(self.public_bytes())
        )
    }
}

impl fmt::Debug for BlsSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BlsSignature({})", hex::encode(self.to_bytes()))
    }
}

impl fmt::Debug for BlsAggSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BlsAggSignature({})", hex::encode(self.to_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn test_bls_sign_verify() {
        let keypair = BlsKeypair::generate().expect("test");
        let msg = b"hello, bls!";
        let sig = BlsSignature::sign(&keypair.secret, msg, DST_TX_SIG);
        assert!(sig.verify(&keypair.public, msg, DST_TX_SIG));
    }

    #[test]
    fn test_bls_aggregate() {
        let msg = b"aggregate signature";
        let keypairs: Vec<_> = (0..3).map(|_| BlsKeypair::generate().expect("t")).collect();
        let sigs: Vec<_> = keypairs
            .iter()
            .map(|k| BlsSignature::sign(&k.secret, msg, DST_TX_SIG))
            .collect();
        let pks: Vec<_> = keypairs.iter().map(|k| k.public).collect();
        let agg = BlsAggSignature::aggregate(&sigs).expect("聚合失败");
        assert!(agg.verify(&pks, msg, DST_TX_SIG));
    }

    #[test]
    fn test_hex_file_rw() {
        let kp = BlsKeypair::generate().expect("test");
        let tmp = NamedTempFile::new().unwrap();
        kp.save_to_hex_file(tmp.path()).unwrap();
        let kp2 = BlsKeypair::load_from_hex_file(tmp.path()).unwrap();
        assert_eq!(kp.secret_bytes(), kp2.secret_bytes());
    }
}
