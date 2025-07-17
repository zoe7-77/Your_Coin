use crate::error::{Result, YourCoinError};
use sled::Db;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Storage {
    db: Db,
    path: PathBuf,
}

impl Storage {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let db = sled::open(&path).map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(Self {
            db,
            path: path.as_ref().to_path_buf(),
        })
    }

    pub fn load_balances(&self) -> Result<Option<Vec<u64>>> {
        if let Some(bytes) = self
            .db
            .get("balances")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
        {
            let bal: Vec<u64> = bincode::deserialize(&bytes)
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            Ok(Some(bal))
        } else {
            Ok(None)
        }
    }

    pub fn save_balances(&self, balances: &[u64]) -> Result<()> {
        let bytes =
            bincode::serialize(balances).map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .insert("balances", bytes)
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub fn load_nonces(&self) -> Result<Option<Vec<u64>>> {
        if let Some(bytes) = self
            .db
            .get("nonces")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
        {
            let ns: Vec<u64> = bincode::deserialize(&bytes)
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            Ok(Some(ns))
        } else {
            Ok(None)
        }
    }

    pub fn save_nonces(&self, nonces: &[u64]) -> Result<()> {
        let bytes =
            bincode::serialize(nonces).map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .insert("nonces", bytes)
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub fn load_registration(&self) -> Result<Option<Vec<u8>>> {
        if let Some(bytes) = self
            .db
            .get("registration")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
        {
            Ok(Some(bytes.to_vec()))
        } else {
            Ok(None)
        }
    }

    pub fn save_registration(&self, data: &[u8]) -> Result<()> {
        self.db
            .insert("registration", data)
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub fn append_cid(&self, cid: &str) -> Result<()> {
        let tree = self
            .db
            .open_tree("cids")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        let key = self
            .db
            .generate_id()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
            .to_be_bytes();
        tree.insert(key, cid.as_bytes())
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub fn append_commitment(&self, commitment: &[u8]) -> Result<()> {
        let tree = self
            .db
            .open_tree("commits")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        let key = self
            .db
            .generate_id()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
            .to_be_bytes();
        tree.insert(key, commitment)
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub fn append_txs(&self, tx_bytes: &[u8]) -> Result<()> {
        let tree = self
            .db
            .open_tree("txs")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        let key = self
            .db
            .generate_id()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
            .to_be_bytes();
        tree.insert(key, tx_bytes)
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub fn list_cids(&self) -> Result<Vec<String>> {
        let tree = self
            .db
            .open_tree("cids")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        let mut out = Vec::new();
        for item in tree.iter() {
            let (_, v) = item.map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            out.push(String::from_utf8(v.to_vec()).unwrap_or_default());
        }
        Ok(out)
    }

    pub fn list_commits(&self) -> Result<Vec<Vec<u8>>> {
        let tree = self
            .db
            .open_tree("commits")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        let mut out = Vec::new();
        for item in tree.iter() {
            let (_, v) = item.map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            out.push(v.to_vec());
        }
        Ok(out)
    }

    pub fn list_txs(&self) -> Result<Vec<Vec<u8>>> {
        let tree = self
            .db
            .open_tree("txs")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        let mut out = Vec::new();
        for item in tree.iter() {
            let (_, v) = item.map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            out.push(v.to_vec());
        }
        Ok(out)
    }

    /// 备份当前数据库文件到指定目录
    pub fn backup_to<P: AsRef<Path>>(&self, dir: P) -> Result<()> {
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir)?;
        for entry in std::fs::read_dir(&self.path)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                let dest = dir.join(entry.file_name());
                std::fs::copy(entry.path(), dest)?;
            }
        }
        Ok(())
    }

    /// 从备份目录恢复数据库（覆盖当前目录）
    pub fn restore_from<P: AsRef<Path>>(&mut self, dir: P) -> Result<()> {
        let dir = dir.as_ref();

        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;

        let backup = self.path.with_extension("bak");
        if backup.exists() {
            std::fs::remove_dir_all(&backup)?;
        }
        if self.path.exists() {
            std::fs::rename(&self.path, &backup)?;
        }

        if let Err(e) = copy_dir(dir, &self.path) {
            let _ = std::fs::rename(&backup, &self.path);
            return Err(YourCoinError::FileIO(e.to_string()));
        }

        match sled::open(&self.path) {
            Ok(db) => {
                let _old = std::mem::replace(&mut self.db, db);
                let _ = std::fs::remove_dir_all(&backup);
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&self.path);
                let _ = std::fs::rename(&backup, &self.path);
                let _ = std::mem::replace(
                    &mut self.db,
                    sled::open(&self.path)
                        .map_err(|e2| YourCoinError::StorageError(e2.to_string()))?,
                );
                Err(YourCoinError::StorageError(e.to_string()))
            }
        }
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}
