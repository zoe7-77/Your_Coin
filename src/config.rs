use crate::error::{Result, YourCoinError};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};

const MAX_MIN_FEE: u64 = 1_000_000_000_000;
const MAX_BLOCK_SIZE_LIMIT: usize = 10 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    // --- 基本链参数 ---
    pub chain_name: String,
    pub genesis_time: u64,
    pub block_time_secs: u64,
    pub initial_balances: Vec<(String, u64)>, // (address, amount)
    pub validator_vrf_keys: Vec<String>,
    pub initial_stakes: Vec<(usize, u64)>,
    pub max_block_size: usize,
    pub min_fee: u64,

    // --- 节点网络参数 ---
    pub p2p_port: u16,
    pub rpc_port: u16,
    /// RPC service authentication key
    pub rpc_api_key: String,
    pub boot_nodes: Vec<String>,
    pub node_key_file: String,
    /// Password for the node private key (optional)
    pub node_key_password: Option<String>,

    // --- 归档节点监听地址与boot nodes ---
    pub archive_listen: String, // e.g. "/ip4/0.0.0.0/tcp/4001"
    /// Initial archive peers to dial
    pub archive_boot_nodes: Vec<String>,

    // --- KZG参数文件 ---
    pub kzg_params_path: String,
    pub kzg_params_hash: String,

    // --- 日志与调试 ---
    pub log_level: String,
    pub metrics_port: u16,
    pub data_dir: String,

    // --- 共识参数 ---
    /// Probability threshold for VRF selection (0-1)
    pub vrf_threshold: f64,
    /// Max VRF wins per account per epoch
    pub vrf_win_limit: usize,

    /// Seconds of inactivity before the wallet auto locks
    pub auto_lock_secs: u64,

    // --- P2P 扩展参数 ---
    /// Maximum number of peer addresses to keep
    pub max_known_addrs: usize,
    /// Gossip heartbeat interval in seconds
    pub gossip_heartbeat_secs: u64,
    /// Target mesh size for gossipsub
    pub gossip_mesh_n: usize,
    /// Minimum mesh size
    pub gossip_mesh_n_low: usize,
    /// Maximum mesh size
    pub gossip_mesh_n_high: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            chain_name: "YourCoin".into(),
            genesis_time: 0,
            block_time_secs: 2,
            initial_balances: vec![
                ("000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000".into(), 60_000_000_000_000),
                ("a622df1416322216cba0c6aa2d72b35b99a0ea3a993909a836ae67a2eac72e9ebcacf65cb9e8dd5cc0c1c5df48e77471".into(), 25_000_000),
                ("b3cae7b182916dfc1dd13cf501d3cbd13deaae737bd6ef0e2ffd06fcb0e7135cc8865387423a8ab610b272e8bfd2a969".into(), 25_000_000),
            ],
            validator_vrf_keys: vec![],
            initial_stakes: vec![],
            max_block_size: 1024 * 200,
            min_fee: 0,
            p2p_port: 31001,
            rpc_port: 31002,
            rpc_api_key: "secret".into(),
            boot_nodes: vec![],
            node_key_file: "node.key".into(),
            node_key_password: None,
            archive_listen: "/ip4/0.0.0.0/tcp/4001".into(),
            archive_boot_nodes: vec![],
            kzg_params_path: "kzg_params.bin".into(),
            kzg_params_hash: "290df373d4df61c02ae33aafa43f208d1b69fa1d90c8be2745798d4ab8c88a03".into(),
            log_level: "info".into(),
            metrics_port: 9100,
            data_dir: "data".into(),
            vrf_threshold: 1.0,
            // Rotation already restricts the proposer. Allow even a single
            // validator to produce every slot in a 100-slot window.
            vrf_win_limit: 100,
            auto_lock_secs: 60,
            max_known_addrs: 10_000,
            gossip_heartbeat_secs: 1,
            gossip_mesh_n: 64,
            gossip_mesh_n_low: 32,
            gossip_mesh_n_high: 96,
        }
    }
}

impl Config {
    /// Hash the consensus inputs only. Ports, paths and RPC secrets are node-local.
    pub fn genesis_id(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let bytes = bincode::serialize(&(
            b"YourCoin/genesis/v4",
            &self.chain_name,
            self.genesis_time,
            &self.initial_balances,
            &self.initial_stakes,
            &self.validator_vrf_keys,
            &self.kzg_params_hash,
            self.block_time_secs,
            self.max_block_size,
            self.min_fee,
            self.vrf_threshold,
            self.vrf_win_limit,
        ))
        .expect("fixed genesis schema");
        Sha256::digest(bytes).into()
    }

    /// Node startup requires an unspendable pool and unique, canonical account keys.
    pub fn validate_genesis(&self) -> Result<()> {
        if self
            .initial_balances
            .first()
            .is_none_or(|v| v.0 != "00".repeat(48))
            || self.chain_name.trim().is_empty()
            || self.kzg_params_hash.len() != 64
        {
            return Err(YourCoinError::ConfigError(
                "invalid genesis pool, chain name or KZG hash".into(),
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for (addr, _) in self.initial_balances.iter().skip(1) {
            let bytes = hex::decode(addr).map_err(|_| YourCoinError::InvalidAccount)?;
            if bytes.len() != 48
                || blst::min_pk::PublicKey::key_validate(&bytes).is_err()
                || !seen.insert(bytes)
            {
                return Err(YourCoinError::ConfigError(
                    "invalid or duplicate genesis owner".into(),
                ));
            }
        }
        Ok(())
    }

    /// Validate configuration for port conflicts and sensible values
    pub fn validate(&self) -> Result<()> {
        if self.p2p_port == self.rpc_port
            || self.p2p_port == self.metrics_port
            || self.rpc_port == self.metrics_port
        {
            return Err(YourCoinError::ConfigError("port conflicts".into()));
        }
        let mut vrfs = std::collections::HashSet::new();
        if self.validator_vrf_keys.len() != self.initial_stakes.len()
            || self.initial_stakes.len() > 256
        {
            return Err(YourCoinError::ConfigError(
                "each validator requires a pinned VRF key (max 256)".into(),
            ));
        }
        for key in &self.validator_vrf_keys {
            let bytes =
                hex::decode(key).map_err(|_| YourCoinError::ConfigError("bad VRF key".into()))?;
            if bytes.len() != 33 || !matches!(bytes[0], 2 | 3) || !vrfs.insert(bytes) {
                return Err(YourCoinError::ConfigError(
                    "invalid or duplicate VRF key".into(),
                ));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for &(index, stake) in &self.initial_stakes {
            let Some((addr, balance)) = self.initial_balances.get(index) else {
                return Err(YourCoinError::InvalidAccount);
            };
            let pk = hex::decode(addr)
                .ok()
                .and_then(|v| blst::min_pk::PublicKey::key_validate(&v).ok())
                .ok_or(YourCoinError::InvalidAccount)?;
            if index == 0 || stake == 0 || stake > *balance || !seen.insert(pk.to_bytes()) {
                return Err(YourCoinError::ConfigError("invalid initial stakes".into()));
            }
        }
        if self.block_time_secs == 0 {
            return Err(YourCoinError::ConfigError(
                "block_time_secs must be > 0".into(),
            ));
        }
        if self.initial_balances.is_empty() {
            return Err(YourCoinError::ConfigError("missing genesis account".into()));
        }
        if self.min_fee > MAX_MIN_FEE {
            return Err(YourCoinError::ConfigError("min_fee too large".into()));
        }
        if self.max_block_size > MAX_BLOCK_SIZE_LIMIT {
            return Err(YourCoinError::ConfigError(
                "max_block_size too large".into(),
            ));
        }
        if self.max_block_size == 0 {
            return Err(YourCoinError::ConfigError(
                "max_block_size must be > 0".into(),
            ));
        }
        if !(0.0 < self.vrf_threshold && self.vrf_threshold <= 1.0) {
            return Err(YourCoinError::ConfigError(
                "vrf_threshold must be in (0,1]".into(),
            ));
        }
        if self.vrf_win_limit == 0 {
            return Err(YourCoinError::ConfigError(
                "vrf_win_limit must be > 0".into(),
            ));
        }
        if self.auto_lock_secs == 0 {
            return Err(YourCoinError::ConfigError(
                "auto_lock_secs must be > 0".into(),
            ));
        }
        if self.max_known_addrs == 0 {
            return Err(YourCoinError::ConfigError(
                "max_known_addrs must be > 0".into(),
            ));
        }
        if self.gossip_heartbeat_secs == 0 {
            return Err(YourCoinError::ConfigError(
                "gossip_heartbeat_secs must be > 0".into(),
            ));
        }
        if !(self.gossip_mesh_n_low <= self.gossip_mesh_n
            && self.gossip_mesh_n <= self.gossip_mesh_n_high)
        {
            return Err(YourCoinError::ConfigError(
                "invalid gossip mesh parameters".into(),
            ));
        }
        if self.rpc_api_key.trim().is_empty() {
            return Err(YourCoinError::ConfigError(
                "rpc_api_key must not be empty".into(),
            ));
        }
        Ok(())
    }

    /// Build GossipParams based on current configuration
    #[cfg(not(target_arch = "wasm32"))]
    pub fn gossip_params(&self) -> crate::p2p::GossipParams {
        crate::p2p::GossipParams {
            heartbeat: std::time::Duration::from_secs(self.gossip_heartbeat_secs),
            mesh_n: self.gossip_mesh_n,
            mesh_n_low: self.gossip_mesh_n_low,
            mesh_n_high: self.gossip_mesh_n_high,
            max_known_addrs: self.max_known_addrs,
        }
    }

    /// 从指定路径读取配置（如 config.toml）
    pub fn load<P: AsRef<Path>>(path: P) -> Result<Self> {
        let mut file = fs::File::open(&path).map_err(|e| YourCoinError::FileIO(e.to_string()))?;
        let mut s = String::new();
        file.read_to_string(&mut s)?;
        let cfg: Config = toml::from_str(&s).map_err(|e| {
            YourCoinError::ConfigError(format!(
                "{}: invalid TOML or configuration field at byte {}",
                path.as_ref().display(),
                e.span().map_or(0, |span| span.start)
            ))
        })?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// 尝试优先读取配置文件，失败则使用默认参数
    pub fn try_load(path: &str) -> Self {
        Self::load(path).unwrap_or_else(|e| {
            log::warn!("[Config] 警告: {:?}; 使用默认配置", e);
            Self::default()
        })
    }

    /// 保存当前配置到文件
    #[allow(dead_code)]
    pub fn save<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        let toml_str = toml::to_string_pretty(self)
            .map_err(|e| YourCoinError::SerializeError(e.to_string()))?;
        use std::fs::OpenOptions;
        use std::io::Write;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;

        let mut file = OpenOptions::new();
        file.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            file.mode(0o600);
        }
        let mut f = file.open(path)?;
        f.write_all(toml_str.as_bytes())?;
        Ok(())
    }

    /// Apply a governance command like `set_min_fee 100`.
    pub fn apply_command(&mut self, cmd: &str) -> Result<()> {
        let parts: Vec<&str> = cmd.split_whitespace().collect();
        if parts.len() != 2 {
            return Err(YourCoinError::InvalidTx("bad gov command".into()));
        }
        let value = parts[1];
        let mut next = self.clone();
        let invalid_int = |_| YourCoinError::InvalidTx("invalid int".into());
        match parts[0] {
            "set_min_fee" => next.min_fee = value.parse().map_err(invalid_int)?,
            "set_block_time_secs" => next.block_time_secs = value.parse().map_err(invalid_int)?,
            "set_max_block_size" => next.max_block_size = value.parse().map_err(invalid_int)?,
            "set_vrf_threshold" => {
                next.vrf_threshold = value
                    .parse()
                    .map_err(|_| YourCoinError::InvalidTx("invalid float".into()))?;
            }
            "set_vrf_win_limit" => next.vrf_win_limit = value.parse().map_err(invalid_int)?,
            _ => return Err(YourCoinError::InvalidTx("unknown command".into())),
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
}

// 单元测试
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_config_rw() {
        let cfg = Config::default();
        let file = tempfile::NamedTempFile::new().unwrap();
        cfg.save(file.path()).unwrap();
        let cfg2 = Config::load(file.path()).unwrap();
        assert_eq!(cfg.chain_name, cfg2.chain_name);
    }

    #[test]
    fn partial_config_preserves_overrides_and_rejects_mistakes() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), "rpc_port = 31003").unwrap();
        let cfg = Config::load(file.path()).unwrap();
        assert_eq!(cfg.rpc_port, 31003);
        assert_eq!(cfg.initial_balances, Config::default().initial_balances);
        for bad in [
            "rpc_prt = 31003",
            "rpc_port = 31001",
            "block_time_secs = 0",
            "initial_balances = []",
        ] {
            fs::write(file.path(), bad).unwrap();
            assert!(Config::load(file.path()).is_err());
        }
    }

    #[test]
    fn rejected_commands_leave_config_unchanged() {
        let mut cfg = Config::default();
        cfg.apply_command("set_min_fee 42").unwrap();
        let before = toml::to_string(&cfg).unwrap();
        for cmd in [
            "set_block_time_secs 0",
            "set_max_block_size 0",
            "set_vrf_threshold NaN",
            "set_vrf_win_limit 0",
            "set_min_fee 1000000000001",
        ] {
            assert!(cfg.apply_command(cmd).is_err());
            assert_eq!(toml::to_string(&cfg).unwrap(), before);
        }
    }

    #[test]
    fn test_validate_ports() {
        let mut cfg = Config::default();
        cfg.rpc_port = cfg.p2p_port;
        assert!(cfg.validate().is_err());
    }
}
