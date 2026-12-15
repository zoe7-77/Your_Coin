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

    /// Commit balances and replay counters together so a restart sees one ledger version.
    pub fn save_accounts(&self, ledger: &crate::Ledger) -> Result<()> {
        self.commit(ledger, &[], None)
    }

    fn read_record(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.db
            .get(key)
            .map(|v| v.map(|b| b.to_vec()))
            .map_err(|e| YourCoinError::StorageError(e.to_string()))
    }

    pub fn certified_block(&self, height: u64) -> Result<Option<Vec<u8>>> {
        self.read_record(format!("cert/{height}").as_bytes())
    }

    pub fn receipt(&self, id: &str) -> Result<Option<u64>> {
        self.read_record(format!("receipt/{id}").as_bytes())?
            .map(|b| {
                bincode::deserialize(&b).map_err(|e| YourCoinError::StorageError(e.to_string()))
            })
            .transpose()
    }

    pub(crate) fn vote_state(&self) -> Result<Option<Vec<u8>>> {
        self.read_record(b"vote-lock")
    }

    pub(crate) fn save_vote_state(&self, state: &[u8]) -> Result<()> {
        self.db
            .insert(b"vote-lock", state)
            .and_then(|_| self.db.flush())
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub(crate) fn restore_metadata(&self, ledger: &mut crate::Ledger) -> Result<()> {
        if let Some(bytes) = self.read_record(b"chain-meta")? {
            (
                ledger.chain,
                ledger.last_active,
                ledger.last_checked,
                ledger.recycled,
            ) = bincode::deserialize(&bytes)
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            if ledger.last_active.len() != ledger.balances.len() {
                return Err(YourCoinError::StorageError(
                    "invalid activity snapshot".into(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn restore_owners(&self, ledger: &mut crate::Ledger) -> Result<()> {
        let bytes = self.read_record(b"owners-v5")?.ok_or_else(|| {
            YourCoinError::StorageError(
                "legacy snapshot lacks owner binding; use a fresh v5 data directory".into(),
            )
        })?;
        let (id, owners): ([u8; 32], Vec<String>) =
            bincode::deserialize(&bytes).map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        if id != ledger.genesis_id
            || !owners.starts_with(&ledger.owners)
            || owners.len() != ledger.balances.len()
        {
            return Err(YourCoinError::StorageError(
                "genesis or account registry mismatch".into(),
            ));
        }
        let mut seen: std::collections::HashSet<_> = ledger.owners.iter().collect();
        for pk in &owners[ledger.owners.len()..] {
            let bytes = hex::decode(pk).map_err(|_| YourCoinError::InvalidAccount)?;
            if pk != &hex::encode(&bytes)
                || bytes.len() != 48
                || !seen.insert(pk)
                || blst::min_pk::PublicKey::key_validate(&bytes).is_err()
            {
                return Err(YourCoinError::StorageError(
                    "invalid registered owner".into(),
                ));
            }
        }
        ledger.owners = owners;
        Ok(())
    }

    pub fn commit(
        &self,
        ledger: &crate::Ledger,
        txs: &[crate::Tx],
        certificate: Option<&[u8]>,
    ) -> Result<()> {
        use sha2::{Digest, Sha256};
        let nonces: Vec<_> = ledger
            .nonces
            .iter()
            .map(|n| n.load(std::sync::atomic::Ordering::SeqCst))
            .collect();
        if ledger.balances.len() != nonces.len() || ledger.owners.len() != nonces.len() {
            return Err(YourCoinError::StorageError("account count mismatch".into()));
        }
        if let Some(previous) = self.read_record(b"owners-v5")? {
            let (id, owners): ([u8; 32], Vec<String>) = bincode::deserialize(&previous)
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            if ledger.genesis_id != id || !ledger.owners.starts_with(&owners) {
                return Err(YourCoinError::StorageError(
                    "cannot reassign an account".into(),
                ));
            }
        }
        let mut batch = sled::Batch::default();
        batch.insert(
            b"owners-v5",
            bincode::serialize(&(ledger.genesis_id, &ledger.owners))
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?,
        );
        if let Some(bytes) = certificate {
            batch.insert(format!("cert/{}", ledger.current_round).as_bytes(), bytes);
            batch.remove(b"vote-lock");
        }
        batch.insert(
            b"chain-meta",
            bincode::serialize(&(
                &ledger.chain,
                &ledger.last_active,
                ledger.last_checked,
                &ledger.recycled,
            ))
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?,
        );
        for tx in txs {
            if let crate::Tx::Transfer(t) = tx {
                let id = hex::encode(Sha256::digest(&t.sig));
                batch.insert(
                    format!("receipt/{id}").as_bytes(),
                    ledger.current_round.to_le_bytes().to_vec(),
                );
            }
        }
        batch.insert(
            b"stakes",
            bincode::serialize(&(&ledger.stakes, ledger.current_round))
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?,
        );
        batch.insert(
            b"governance",
            bincode::serialize(&ledger.governance)
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?,
        );
        for (key, values) in [("balances", &ledger.balances), ("nonces", &nonces)] {
            let bytes = bincode::serialize(values)
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            batch.insert(key.as_bytes(), bytes);
        }
        self.db
            .apply_batch(batch)
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.db
            .flush()
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(())
    }

    pub(crate) fn load_stakes(&self) -> Result<Option<(Vec<u64>, u64)>> {
        self.db
            .get("stakes")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
            .map(|bytes| {
                bincode::deserialize(&bytes).map_err(|e| YourCoinError::StorageError(e.to_string()))
            })
            .transpose()
    }

    pub(crate) fn load_governance(&self) -> Result<crate::ledger::Governance> {
        match self
            .db
            .get("governance")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
        {
            Some(bytes) => {
                bincode::deserialize(&bytes).map_err(|e| YourCoinError::StorageError(e.to_string()))
            }
            None => Ok(Default::default()),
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

const RECORDS: [&str; 6] = [
    "balances",
    "nonces",
    "stakes",
    "owners-v5",
    "chain-meta",
    "governance",
];
pub const MAX_CHECKPOINT: u64 = 256 * 1024 * 1024;
#[derive(serde::Serialize, serde::Deserialize)]
struct Checkpoint {
    genesis: [u8; 32],
    height: u64,
    root: Vec<u8>,
    records: [Vec<u8>; 6],
    cert: Vec<u8>,
}
fn checkpoint_error(e: impl std::fmt::Display) -> YourCoinError {
    YourCoinError::StorageError(e.to_string())
}
fn root(l: &crate::Ledger) -> Result<Vec<u8>> {
    use ark_serialize::CanonicalSerialize;
    let mut v = vec![];
    l.commitment
        .serialize_compressed(&mut v)
        .map_err(checkpoint_error)?;
    Ok(v)
}
impl Storage {
    /// Offline only. Do not export local vote locks, credentials or receipt history.
    pub fn export_checkpoint(&self, cfg: &crate::Config) -> Result<Vec<u8>> {
        let l = crate::Ledger::new_with_store(vec![], Some(self), cfg)?;
        let height = l.current_round;
        let cert = self
            .certified_block(height)?
            .ok_or_else(|| checkpoint_error("missing certified tip"))?;
        crate::consensus::check_tip(&l, &cert)?;
        let mut records: [Vec<u8>; 6] = Default::default();
        for (k, v) in RECORDS.iter().zip(&mut records) {
            *v = self
                .read_record(k.as_bytes())?
                .ok_or_else(|| checkpoint_error("incomplete ledger"))?;
        }
        let data = bincode::serialize(&Checkpoint {
            genesis: l.genesis_id(),
            height,
            root: root(&l)?,
            records,
            cert,
        })
        .map_err(checkpoint_error)?;
        if data.len() as u64 > MAX_CHECKPOINT {
            return Err(checkpoint_error("checkpoint too large"));
        }
        Ok(data)
    }
    pub fn import_checkpoint(&self, cfg: &crate::Config, data: &[u8], pin: &str) -> Result<u64> {
        use bincode::Options;
        use sha2::{Digest, Sha256};
        if !self.db.is_empty()
            || data.len() as u64 > MAX_CHECKPOINT
            || hex::encode(Sha256::digest(data)) != pin
        {
            return Err(checkpoint_error(
                "nonempty destination or bad checkpoint pin/size",
            ));
        }
        let c: Checkpoint = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_CHECKPOINT)
            .reject_trailing_bytes()
            .deserialize(data)
            .map_err(checkpoint_error)?;
        if c.height == 0 || c.genesis != cfg.genesis_id() {
            return Err(checkpoint_error("wrong chain or height"));
        }
        let mut batch = sled::Batch::default();
        for (k, v) in RECORDS.iter().zip(c.records) {
            batch.insert(k.as_bytes(), v)
        }
        batch.insert(format!("cert/{}", c.height).as_bytes(), c.cert.as_slice());
        let staging = Self {
            db: sled::Config::new()
                .temporary(true)
                .open()
                .map_err(checkpoint_error)?,
            path: Default::default(),
        };
        staging
            .db
            .apply_batch(batch.clone())
            .map_err(checkpoint_error)?;
        let l = crate::Ledger::new_with_store(vec![], Some(&staging), cfg)?;
        crate::consensus::check_tip(&l, &c.cert)?;
        let r = &l.chain.registry;
        if l.current_round != c.height
            || root(&l)? != c.root
            || r.committee.is_empty()
            || r.committee.iter().any(|i| !r.keys.contains_key(i))
            || r.keys
                .iter()
                .any(|(&i, k)| i == 0 || i >= l.stakes.len() || k.len() != 33)
        {
            return Err(checkpoint_error("invalid checkpoint state"));
        }
        self.db
            .apply_batch(batch)
            .and_then(|_| self.db.flush())
            .map_err(checkpoint_error)?;
        Ok(c.height)
    }
}
