use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use serde::{Deserialize, Serialize};

#[derive(Default)]
struct Inner {
    ip_info: HashMap<String, IpInfo>,
    total: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct IpInfo {
    count: u64,
    next_allowed: u64,
}

#[derive(Serialize, Deserialize)]
struct StoredTracker {
    ip_info: HashMap<String, IpInfo>,
    total: u64,
}

/// Track how many accounts are registered per IP address
#[derive(Clone, Default)]
pub struct RegistrationTracker {
    inner: Arc<Mutex<Inner>>, // mutex guards the entire tracker
}

impl RegistrationTracker {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    /// Determine the reward based on the global registration count
    fn tier_reward(total: u64) -> u64 {
        match total {
            0..=99_999 => 100_000,
            100_000..=199_999 => 10_000,
            _ => 100,
        }
    }

    /// Check if `ip` is allowed to register at current total count
    fn can_register_locked(inner: &Inner, ip: &str) -> bool {
        inner
            .ip_info
            .get(ip)
            .map(|info| inner.total >= info.next_allowed)
            .unwrap_or(true)
    }

    /// Attempt to register from `ip`. Returns reward if allowed, None otherwise.
    pub fn register(&self, ip: &str) -> Option<u64> {
        let mut inner = match self.inner.lock() {
            Ok(i) => i,
            Err(_) => return None,
        };
        if !Self::can_register_locked(&inner, ip) {
            return None;
        }
        let reward = Self::tier_reward(inner.total);
        inner.total += 1;
        let total = inner.total;
        let entry = inner
            .ip_info
            .entry(ip.to_string())
            .or_insert_with(IpInfo::default);
        entry.count += 1;
        entry.next_allowed = total + 1000;
        Some(reward)
    }

    /// Get how many times `ip` has registered
    pub fn get(&self, ip: &str) -> u64 {
        let inner = match self.inner.lock() {
            Ok(i) => i,
            Err(_) => return 0,
        };
        inner.ip_info.get(ip).map(|i| i.count).unwrap_or(0)
    }

    /// Total number of accounts registered
    pub fn total(&self) -> u64 {
        match self.inner.lock() {
            Ok(i) => i.total,
            Err(_) => 0,
        }
    }

    pub fn load_from_storage(store: &crate::Storage) -> crate::error::Result<Self> {
        if let Some(bytes) = store.load_registration()? {
            let stored: StoredTracker = bincode::deserialize(&bytes)
                .map_err(|e| crate::error::YourCoinError::StorageError(e.to_string()))?;
            Ok(Self {
                inner: Arc::new(Mutex::new(Inner {
                    ip_info: stored.ip_info,
                    total: stored.total,
                })),
            })
        } else {
            Ok(Self::new())
        }
    }

    pub fn save_to_storage(&self, store: &crate::Storage) -> crate::error::Result<()> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| crate::error::YourCoinError::StorageError("lock".into()))?;
        let stored = StoredTracker {
            ip_info: inner.ip_info.clone(),
            total: inner.total,
        };
        drop(inner);
        let bytes = bincode::serialize(&stored)
            .map_err(|e| crate::error::YourCoinError::StorageError(e.to_string()))?;
        store.save_registration(&bytes)
    }
}
