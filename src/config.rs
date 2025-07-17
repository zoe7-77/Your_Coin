use crate::error::{Result, YourCoinError};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path, time::Duration};

const MAX_MIN_FEE: u64 = 1_000_000_000_000;
const MAX_BLOCK_SIZE_LIMIT: usize = 10 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Config {
    // --- 基本链参数 ---
    pub chain_name: String,
    pub genesis_time: u64,
    pub block_time_secs: u64,
    pub initial_balances: Vec<(String, u64)>, // (address, amount)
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
            kzg_params_hash: "7798a9c3b9b3787ac50f8e0d0f9f5eb6b8b5528015b092bb39dd7352ef22ae1d".into(),
            log_level: "info".into(),
            metrics_port: 9100,
            data_dir: "data".into(),
            vrf_threshold: 1.0,
            vrf_win_limit: 1,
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
    /// Validate configuration for port conflicts and sensible values
    pub fn validate(&self) -> Result<()> {
        if self.p2p_port == self.rpc_port
            || self.p2p_port == self.metrics_port
            || self.rpc_port == self.metrics_port
        {
            return Err(YourCoinError::ConfigError("port conflicts".into()));
        }
        if self.block_time_secs == 0 {
            return Err(YourCoinError::ConfigError(
                "block_time_secs must be > 0".into(),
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
        if self.rpc_api_key.is_empty() {
            return Err(YourCoinError::ConfigError(
                "rpc_api_key must not be empty".into(),
            ));
        }
        Ok(())
    }

    /// Build GossipParams based on current configuration
    pub fn gossip_params(&self) -> crate::p2p::GossipParams {
        crate::p2p::GossipParams {
            heartbeat: Duration::from_secs(self.gossip_heartbeat_secs),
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
        let cfg: Config =
            toml::from_str(&s).map_err(|e| YourCoinError::ConfigError(e.to_string()))?;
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
        match parts[0] {
            "set_min_fee" => {
                let v: u64 = value
                    .parse()
                    .map_err(|_| YourCoinError::InvalidTx("invalid int".into()))?;
                if v > MAX_MIN_FEE {
                    return Err(YourCoinError::ConfigError("min_fee too large".into()));
                }
                self.min_fee = v;
            }
            "set_block_time_secs" => {
                self.block_time_secs = value
                    .parse()
                    .map_err(|_| YourCoinError::InvalidTx("invalid int".into()))?;
            }
            "set_max_block_size" => {
                let v: usize = value
                    .parse()
                    .map_err(|_| YourCoinError::InvalidTx("invalid int".into()))?;
                if v > MAX_BLOCK_SIZE_LIMIT {
                    return Err(YourCoinError::ConfigError(
                        "max_block_size too large".into(),
                    ));
                }
                self.max_block_size = v;
            }
            "set_vrf_threshold" => {
                self.vrf_threshold = value
                    .parse()
                    .map_err(|_| YourCoinError::InvalidTx("invalid float".into()))?;
            }
            "set_vrf_win_limit" => {
                self.vrf_win_limit = value
                    .parse()
                    .map_err(|_| YourCoinError::InvalidTx("invalid int".into()))?;
            }
            _ => return Err(YourCoinError::InvalidTx("unknown command".into())),
        }
        self.validate()
    }
}

// 单元测试
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_config_rw() {
        let cfg = Config::default();
        cfg.save("test_config.toml").unwrap();
        let cfg2 = Config::load("test_config.toml").unwrap();
        assert_eq!(cfg.chain_name, cfg2.chain_name);
        std::fs::remove_file("test_config.toml").unwrap();
    }

    #[test]
    fn test_validate_ports() {
        let mut cfg = Config::default();
        cfg.rpc_port = cfg.p2p_port;
        assert!(cfg.validate().is_err());
    }
}
