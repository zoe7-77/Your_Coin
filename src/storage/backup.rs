//! Logical backup avoids copying a live sled file or omitting external blobs.
//! The primary is authoritative. After a mirror failure no further deltas are
//! sent until a new full reconciliation has succeeded.
use super::{checkpoint_error as err, Storage};
use crate::error::Result;
use sled::{Batch, Db};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

pub(super) type Mirror = Arc<Mutex<Option<Db>>>;

fn reconcile(source: &Db, dest: &Db) -> Result<()> {
    // Named archive trees are auxiliary. Publish the atomic state tree last.
    let mut names = source.tree_names();
    for name in dest.tree_names() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort_by_key(|k| k == &source.name());
    for name in names {
        let from = source.open_tree(&name).map_err(err)?;
        let to = dest.open_tree(&name).map_err(err)?;
        let mut changes = Batch::default();
        for row in from.iter() {
            let (k, v) = row.map_err(err)?;
            if to.get(&k).map_err(err)?.as_ref() != Some(&v) {
                changes.insert(k, v);
            }
        }
        for k in to.iter().keys() {
            let k = k.map_err(err)?;
            if !from.contains_key(&k).map_err(err)? {
                changes.remove(k);
            }
        }
        to.apply_batch(changes).map_err(err)?;
    }
    dest.flush().map_err(err)?;
    Ok(())
}

impl Storage {
    pub(super) fn apply(&self, name: Option<&str>, batch: Batch) -> Result<()> {
        let mut mirror = self
            .mirror
            .lock()
            .map_err(|_| err("backup lock poisoned"))?;
        let write = |db: &Db, changes: Batch| -> sled::Result<()> {
            match name {
                Some(name) => db.open_tree(name)?.apply_batch(changes)?,
                None => db.apply_batch(changes)?,
            }
            db.flush()?;
            Ok(())
        };
        if let Some(other) = mirror.as_ref() {
            write(&self.db, batch.clone()).map_err(err)?;
            if let Err(e) = write(other, batch) {
                *mirror = None;
                log::error!("incremental backup disabled until resync: {e}");
            }
        } else {
            write(&self.db, batch).map_err(err)?;
        }
        Ok(())
    }

    pub(super) fn put(&self, k: &[u8], v: &[u8]) -> Result<()> {
        let mut batch = Batch::default();
        batch.insert(k, v);
        self.apply(None, batch)
    }

    pub(super) fn append(&self, name: &str, v: &[u8]) -> Result<()> {
        // The mirror has its own sled ID generator. Use the tree's highest ID
        // to preserve append order if a backup becomes a primary.
        let _guard = self
            .archive
            .lock()
            .map_err(|_| err("archive lock poisoned"))?;
        let tree = self.db.open_tree(name).map_err(err)?;
        let id = match tree.last().map_err(err)? {
            None => 0,
            Some((k, _)) => u64::from_be_bytes(k.as_ref().try_into().map_err(err)?)
                .checked_add(1)
                .ok_or_else(|| err("archive full"))?,
        };
        let mut batch = Batch::default();
        batch.insert(&id.to_be_bytes(), v);
        self.apply(Some(name), batch)
    }

    /// Start before spawning writers. Refuse to overwrite an unrelated or
    /// newer account database when attaching a backup.
    pub fn enable_backup(&self, dir: impl AsRef<Path>) -> Result<()> {
        let source = self.pages()?;
        let mut mirror = self
            .mirror
            .lock()
            .map_err(|_| err("backup lock poisoned"))?;
        let backup = Self::open(dir)?;
        if !backup.db.is_empty() {
            let old = backup.pages()?;
            match (source.as_ref(), old.as_ref()) {
                (None, None)
                    if self.read_record(b"owners-v5")?.is_some()
                        && self.read_record(b"owners-v5")?
                            == backup.read_record(b"owners-v5")?
                        && self.read_record(b"chain-meta")?
                            == backup.read_record(b"chain-meta")? => {}
                (Some(a), Some(b))
                    if a.head.genesis == b.head.genesis
                        && a.head.round >= b.head.round
                        && (a.head.round != b.head.round
                            || a.head.chain.tip == b.head.chain.tip)
                        && a.owners.starts_with(&b.owners) => {}
                _ => {
                    return Err(err(
                        "incompatible backup, preserve it and use a fresh backup directory",
                    ))
                }
            }
        }
        reconcile(&self.db, &backup.db)?;
        *mirror = Some(backup.db);
        Ok(())
    }

    /// Create a standalone logical snapshot in a new directory.
    pub fn backup_to(&self, dir: impl AsRef<Path>) -> Result<()> {
        let _guard = self
            .mirror
            .lock()
            .map_err(|_| err("backup lock poisoned"))?;
        let dest = sled::open(dir).map_err(err)?;
        if !dest.is_empty() || dest.tree_names().len() > 1 {
            return Err(err("backup destination must be empty"));
        }
        reconcile(&self.db, &dest)
    }

    pub fn restore_from(&mut self, dir: impl AsRef<Path>) -> Result<()> {
        if !dir.as_ref().join("db").is_file() {
            return Err(err("missing backup database"));
        }
        if Arc::strong_count(&self.pages) != 1
            || self
                .mirror
                .lock()
                .map_err(|_| err("backup lock poisoned"))?
                .is_some()
        {
            return Err(err("restore requires exclusive storage access"));
        }
        if self.vote_state()?.is_some()
            || self.read_record(b"owners-v5")?.is_some()
            || self.pages()?.is_some()
        {
            return Err(err("restore a ledger only into an empty database"));
        }
        let backup = Self::open(dir)?;
        if backup.load_balances()?.is_none() {
            return Err(err("no balances in backup"));
        }
        reconcile(&backup.db, &self.db)?;
        self.pages = Default::default();
        Ok(())
    }
}
