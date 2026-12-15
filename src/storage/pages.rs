//! One revision of account state. Only publish the cache after the primary flush.
use super::{checkpoint_error as err, Storage, MAX_CHECKPOINT, RECORDS};
use crate::{
    error::Result,
    ledger::{ChainState, Governance, MAX_ACCOUNTS, SHARD_WIDTH},
    Ledger,
};
use bincode::Options;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::sync::{atomic::Ordering, Arc, Mutex, MutexGuard};

const HEADER: &[u8] = b"accounts-v1/header";
const MARKER: &[u8] = b"pg1";
pub(super) type Cache = Arc<Mutex<Option<Snapshot>>>;

#[derive(Serialize, Deserialize)]
pub(super) struct Header {
    pub genesis: [u8; 32],
    count: usize,
    pub round: u64,
    pub chain: ChainState,
    pub last_checked: usize,
    pub recycled: Vec<usize>,
    pub governance: Governance,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Columns {
    pub balances: Vec<u64>,
    pub nonces: Vec<u64>,
    pub stakes: Vec<u64>,
    pub active: Vec<u64>,
}

pub(super) struct Snapshot {
    pub head: Header,
    pub owners: Vec<String>,
    pub data: Columns,
}

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit((bytes.len() as u64).min(MAX_CHECKPOINT))
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(err)
}

fn encode<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_CHECKPOINT)
        .serialize(value)
        .map_err(err)
}

impl Columns {
    fn check(&self, count: usize) -> Result<()> {
        if !(1..=MAX_ACCOUNTS).contains(&count)
            || [&self.balances, &self.nonces, &self.stakes, &self.active]
                .iter()
                .any(|v| v.len() != count)
        {
            return Err(err("invalid account column length"));
        }
        Ok(())
    }

    // Slice tuples have the same bincode representation as the four Vec fields.
    fn slice(&self, start: usize, end: usize) -> (&[u64], &[u64], &[u64], &[u64]) {
        (
            &self.balances[start..end],
            &self.nonces[start..end],
            &self.stakes[start..end],
            &self.active[start..end],
        )
    }
}

impl Storage {
    fn required<T: DeserializeOwned>(&self, key: &str) -> Result<T> {
        let value = self
            .db
            .get(key)
            .map_err(err)?
            .ok_or_else(|| err(format!("missing {key}")))?;
        decode(&value)
    }

    pub(super) fn pages(&self) -> Result<MutexGuard<'_, Option<Snapshot>>> {
        let mut cache = self.pages.lock().map_err(|_| err("page lock poisoned"))?;
        if cache.is_some() {
            return Ok(cache);
        }
        let marker = self.db.get("balances").map_err(err)?;
        let Some(bytes) = self.db.get(HEADER).map_err(err)? else {
            if marker.as_deref() == Some(MARKER)
                || self
                    .db
                    .scan_prefix(b"accounts-v1/")
                    .next()
                    .transpose()
                    .map_err(err)?
                    .is_some()
            {
                return Err(err("missing page header"));
            }
            // A bound V5 snapshot must contain all six records. Read it
            // strictly and defer migration until a successful write. This
            // also lets backup reconciliation compare old and new layouts.
            if self.db.contains_key("owners-v5").map_err(err)? {
                let (genesis, owners): ([u8; 32], Vec<String>) = self.required("owners-v5")?;
                let (chain, active, last_checked, recycled) = self.required("chain-meta")?;
                let (stakes, round) = self.required("stakes")?;
                let count = owners.len();
                let data = Columns {
                    balances: self.required("balances")?,
                    nonces: self.required("nonces")?,
                    stakes,
                    active,
                };
                data.check(count)?;
                let head = Header {
                    genesis,
                    count,
                    chain,
                    round,
                    last_checked,
                    recycled,
                    governance: self.required("governance")?,
                };
                *cache = Some(Snapshot { head, owners, data });
            } else {
                // Preserve the standalone balances API, but never treat
                // orphaned ledger state as a fresh genesis.
                for k in ["stakes", "chain-meta", "governance"] {
                    if self.db.contains_key(k).map_err(err)? {
                        return Err(err("missing owner binding"));
                    }
                }
                if marker.is_none()
                    && (self.db.contains_key("vote-lock").map_err(err)?
                        || self
                            .db
                            .scan_prefix(b"cert/")
                            .next()
                            .transpose()
                            .map_err(err)?
                            .is_some())
                {
                    return Err(err("missing ledger for consensus records"));
                }
            }
            return Ok(cache);
        };
        let head: Header = decode(&bytes)?;
        if marker.as_deref() != Some(MARKER) || !(1..=MAX_ACCOUNTS).contains(&head.count) {
            return Err(err("invalid page marker or count"));
        }
        let mut data = Columns::default();
        let mut owners = Vec::with_capacity(head.count);
        for i in 0..head.count.div_ceil(SHARD_WIDTH) {
            let len = (head.count - i * SHARD_WIDTH).min(SHARD_WIDTH);
            let page: Columns = self.required(&format!("accounts-v1/data/{i}"))?;
            let keys: Vec<String> = self.required(&format!("accounts-v1/owners/{i}"))?;
            page.check(len)?;
            if keys.len() != len {
                return Err(err("invalid owner page length"));
            }
            owners.extend(keys);
            data.balances.extend(page.balances);
            data.nonces.extend(page.nonces);
            data.stakes.extend(page.stakes);
            data.active.extend(page.active);
        }
        *cache = Some(Snapshot { head, owners, data });
        Ok(cache)
    }

    pub(super) fn commit_pages(&self, ledger: &Ledger, mut batch: sled::Batch) -> Result<()> {
        let mut cache = self.pages()?;
        // Take ownership before validation so every failure invalidates the cache.
        let previous = cache.take();
        let count = ledger.balances.len();
        if !(1..=MAX_ACCOUNTS).contains(&count)
            || ledger.owners.len() != count
            || ledger.nonces.len() != count
            || ledger.stakes.len() != count
            || ledger.last_active.len() != count
        {
            return Err(err("account count mismatch"));
        }
        let old_count = previous.as_ref().map_or(0, |s| s.head.count);
        if let Some(old) = &previous {
            if ledger.genesis_id() != old.head.genesis || !ledger.owners.starts_with(&old.owners) {
                return Err(err("cannot reassign an account"));
            }
        } else if self.db.contains_key("balances").map_err(err)?
            || self.db.contains_key("nonces").map_err(err)?
        {
            return Err(err("unbound legacy accounts"));
        }
        let first = !self.db.contains_key(HEADER).map_err(err)?;
        if first {
            for key in &RECORDS[1..] {
                batch.remove(key.as_bytes());
            }
            batch.insert(b"balances", MARKER);
        }
        let head = Header {
            genesis: ledger.genesis_id(),
            count,
            round: ledger.current_round,
            chain: ledger.chain.clone(),
            last_checked: ledger.last_checked,
            recycled: ledger.recycled.clone(),
            governance: ledger.governance.clone(),
        };
        let data = Columns {
            balances: ledger.balances.clone(),
            nonces: ledger
                .nonces
                .iter()
                .map(|n| n.load(Ordering::SeqCst))
                .collect(),
            stakes: ledger.stakes.clone(),
            active: ledger.last_active.clone(),
        };
        batch.insert(HEADER, encode(&head)?);
        for (i, start) in (0..count).step_by(SHARD_WIDTH).enumerate() {
            let end = (start + SHARD_WIDTH).min(count);
            if first || end > old_count {
                batch.insert(
                    format!("accounts-v1/owners/{i}").as_bytes(),
                    encode(&ledger.owners[start..end])?,
                );
            }
            let page = data.slice(start, end);
            if first
                || end > old_count
                || previous
                    .as_ref()
                    .is_none_or(|s| s.data.slice(start, end) != page)
            {
                batch.insert(format!("accounts-v1/data/{i}").as_bytes(), encode(&page)?);
            }
        }
        self.apply(None, batch)?;
        let mut owners = previous.map(|s| s.owners).unwrap_or_default();
        owners.extend_from_slice(&ledger.owners[old_count..]);
        *cache = Some(Snapshot { head, owners, data });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    fn fixture() -> (tempfile::TempDir, Storage, Ledger) {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path()).unwrap();
        let ledger = Ledger::new(vec![10, 20, 30], &Config::default()).unwrap();
        db.save_accounts(&ledger).unwrap();
        (dir, db, ledger)
    }

    #[test]
    fn only_changed_pages_and_owner_tail_are_written() {
        let (_dir, db, mut l) = fixture();
        // Synthetic storage columns, no signing or consensus involved.
        let append = |l: &mut Ledger| {
            l.balances.push(1);
            l.nonces.push(0.into());
            l.owners.push(format!("{:096x}", l.owners.len()));
            l.stakes.push(0);
            l.last_active.push(0);
        };
        while l.balances.len() <= SHARD_WIDTH {
            append(&mut l)
        }
        db.save_accounts(&l).unwrap();
        // A fresh empty mirror captures exactly the keys in each delta,
        // including redundant inserts that a before/after comparison misses.
        let changed = |l: &Ledger| {
            let capture = sled::Config::new().temporary(true).open().unwrap();
            *db.mirror.lock().unwrap() = Some(capture.clone());
            db.clone().save_accounts(l).unwrap();
            capture
                .iter()
                .keys()
                .map(|k| String::from_utf8(k.unwrap().to_vec()).unwrap())
                .collect::<Vec<_>>()
        };
        l.nonces[SHARD_WIDTH].store(1, Ordering::SeqCst);

        assert_eq!(changed(&l), ["accounts-v1/data/1", "accounts-v1/header"]);
        append(&mut l);

        assert_eq!(
            changed(&l),
            [
                "accounts-v1/data/1",
                "accounts-v1/header",
                "accounts-v1/owners/1"
            ]
        );

        assert_eq!(changed(&l), ["accounts-v1/header"]);
    }

    #[test]
    fn reject_corrupt_or_incomplete_pages() {
        let (_dir, db, _l) = fixture();
        let load = || {
            *db.pages.lock().unwrap() = None;
            assert!(Ledger::new_with_store(vec![], Some(&db), &Config::default()).is_err());
        };
        for key in [
            HEADER,
            b"accounts-v1/data/0",
            b"accounts-v1/owners/0",
            b"balances",
        ] {
            let value = db.db.remove(key).unwrap().unwrap();
            load();
            let mut extra = value.to_vec();
            extra.push(0);
            db.db.insert(key, extra).unwrap();
            load();
            db.db.insert(key, value).unwrap();
        }
        let mut page: Columns = db.required("accounts-v1/data/0").unwrap();
        page.active.pop();
        db.db
            .insert("accounts-v1/data/0", encode(&page).unwrap())
            .unwrap();
        load();
    }

    #[test]
    fn failed_save_drops_cache_and_preserves_vote_lock() {
        let (_dir, db, mut l) = fixture();
        db.save_vote_state(b"locked").unwrap();
        l.owners.swap(1, 2);
        assert!(db.commit(&l, &[], Some(b"invalid")).is_err());
        assert!(db.pages.lock().unwrap().is_none());
        assert!(db.certified_block(0).unwrap().is_none());
        l.owners.swap(1, 2);
        l.genesis_id[0] ^= 1;
        assert!(db.save_accounts(&l).is_err());
        l.genesis_id[0] ^= 1;
        db.save_accounts(&l).unwrap();
        assert_eq!(db.vote_state().unwrap().unwrap(), b"locked");
        db.commit(&l, &[], Some(b"certificate")).unwrap();
        assert!(db.vote_state().unwrap().is_none());
    }

    #[test]
    fn restore_preserves_vote_and_requires_exclusive_access() {
        let (_dir, db, l) = fixture();
        let mirror = tempfile::tempdir().unwrap();
        db.enable_backup(mirror.path()).unwrap();
        db.save_vote_state(b"round lock").unwrap();
        db.save_accounts(&l).unwrap();
        drop(db);
        let dir = tempfile::tempdir().unwrap();
        let mut dest = Storage::open(dir.path()).unwrap();
        let reader = dest.clone();
        assert!(dest.restore_from(mirror.path()).is_err());
        drop(reader);
        dest.restore_from(mirror.path()).unwrap();
        assert_eq!(dest.vote_state().unwrap().unwrap(), b"round lock");
        let other = tempfile::tempdir().unwrap();
        let mut locked = Storage::open(other.path()).unwrap();
        locked.save_vote_state(b"local").unwrap();
        assert!(locked.restore_from(mirror.path()).is_err());
        assert_eq!(locked.vote_state().unwrap().unwrap(), b"local");
    }
}
