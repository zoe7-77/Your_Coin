mod backup;
mod pages;
use crate::error::{Result, YourCoinError};
use sled::Db;
use std::path::Path;

#[derive(Clone)]
pub struct Storage {
    revision: std::sync::Arc<std::sync::Mutex<()>>,
    pages: pages::Cache,
    db: Db,
    mirror: backup::Mirror,
    archive: std::sync::Arc<std::sync::Mutex<()>>,
}

impl Storage {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let db = sled::open(&path).map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        Ok(Self {
            revision: Default::default(),
            pages: Default::default(),
            db,
            mirror: Default::default(),
            archive: Default::default(),
        })
    }

    // Hold across all columns of a restore, including the legacy migration path.
    pub(crate) fn revision(&self) -> Result<std::sync::MutexGuard<'_, ()>> {
        self.revision
            .lock()
            .map_err(|_| checkpoint_error("ledger revision lock poisoned"))
    }
    pub(crate) fn initialize(&self, ledger: &crate::Ledger) -> Result<()> {
        self.commit_pages(ledger, sled::Batch::default())
    }

    pub fn load_balances(&self) -> Result<Option<Vec<u64>>> {
        if let Some(s) = self.pages()?.as_ref() {
            return Ok(Some(s.data.balances.clone()));
        }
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
        self.put(b"vote-lock", state)
    }

    pub(crate) fn restore_metadata(&self, ledger: &mut crate::Ledger) -> Result<()> {
        if let Some(s) = self.pages()?.as_ref() {
            ledger.chain = s.head.chain.clone();
            ledger.last_active = s.data.active.clone();
            ledger.last_checked = s.head.last_checked;
            ledger.recycled = s.head.recycled.clone();
            return Ok(());
        }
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
        let (id, owners) = if let Some(s) = self.pages()?.as_ref() {
            (s.head.genesis, s.owners.clone())
        } else {
            let bytes = self.read_record(b"owners-v5")?.ok_or_else(|| {
                YourCoinError::StorageError(
                    "legacy snapshot lacks owner binding; use a fresh v5 data directory".into(),
                )
            })?;
            let (id, owners): ([u8; 32], Vec<String>) = bincode::deserialize(&bytes)
                .map_err(|e| YourCoinError::StorageError(e.to_string()))?;
            (id, owners)
        };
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
        let _revision = self.revision()?;
        let mut batch = sled::Batch::default();
        if let Some(bytes) = certificate {
            batch.insert(format!("cert/{}", ledger.current_round).as_bytes(), bytes);
            batch.remove(b"vote-lock");
        }
        for tx in txs {
            if let crate::Tx::Transfer(t) = tx {
                let id = hex::encode(Sha256::digest(&t.sig));
                batch.insert(
                    format!("receipt/{id}").as_bytes(),
                    ledger.current_round.to_le_bytes().to_vec(),
                );
            }
        }
        self.commit_pages(ledger, batch)
    }

    pub(crate) fn load_stakes(&self) -> Result<Option<(Vec<u64>, u64)>> {
        if let Some(s) = self.pages()?.as_ref() {
            return Ok(Some((s.data.stakes.clone(), s.head.round)));
        }
        self.db
            .get("stakes")
            .map_err(|e| YourCoinError::StorageError(e.to_string()))?
            .map(|bytes| {
                bincode::deserialize(&bytes).map_err(|e| YourCoinError::StorageError(e.to_string()))
            })
            .transpose()
    }

    pub(crate) fn load_governance(&self) -> Result<crate::ledger::Governance> {
        if let Some(s) = self.pages()?.as_ref() {
            return Ok(s.head.governance.clone());
        }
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
        let _revision = self.revision()?;
        let guard = self.pages()?;
        if guard.is_some() {
            return Err(checkpoint_error("use save_accounts for paged databases"));
        }
        let bytes =
            bincode::serialize(balances).map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.put(b"balances", &bytes)
    }

    pub fn load_nonces(&self) -> Result<Option<Vec<u64>>> {
        if let Some(s) = self.pages()?.as_ref() {
            return Ok(Some(s.data.nonces.clone()));
        }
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
        let _revision = self.revision()?;
        let guard = self.pages()?;
        if guard.is_some() {
            return Err(checkpoint_error("use save_accounts for paged databases"));
        }
        let bytes =
            bincode::serialize(nonces).map_err(|e| YourCoinError::StorageError(e.to_string()))?;
        self.put(b"nonces", &bytes)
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
        self.put(b"registration", data)
    }

    pub fn append_cid(&self, cid: &str) -> Result<()> {
        self.append("cids", cid.as_bytes())
    }

    pub fn append_commitment(&self, commitment: &[u8]) -> Result<()> {
        self.append("commits", commitment)
    }

    pub fn append_txs(&self, tx_bytes: &[u8]) -> Result<()> {
        self.append("txs", tx_bytes)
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
        // Keep the portable checkpoint schema independent of disk layout.
        let nonces: Vec<_> = l
            .nonces
            .iter()
            .map(|n| n.load(std::sync::atomic::Ordering::SeqCst))
            .collect();
        let records = [
            bincode::serialize(&l.balances).map_err(checkpoint_error)?,
            bincode::serialize(&nonces).map_err(checkpoint_error)?,
            bincode::serialize(&(&l.stakes, l.current_round)).map_err(checkpoint_error)?,
            bincode::serialize(&(l.genesis_id(), l.owners())).map_err(checkpoint_error)?,
            bincode::serialize(&(&l.chain, &l.last_active, l.last_checked, &l.recycled))
                .map_err(checkpoint_error)?,
            bincode::serialize(&l.governance).map_err(checkpoint_error)?,
        ];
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
        let _revision = self.revision()?;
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
            revision: Default::default(),
            pages: Default::default(),
            db: sled::Config::new()
                .temporary(true)
                .open()
                .map_err(checkpoint_error)?,
            mirror: Default::default(),
            archive: Default::default(),
        };
        staging.db.apply_batch(batch).map_err(checkpoint_error)?;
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
        let mut imported = sled::Batch::default();
        imported.insert(format!("cert/{}", c.height).as_bytes(), c.cert);
        self.commit_pages(&l, imported)?;
        Ok(c.height)
    }
}
