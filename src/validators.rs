use crate::{
    bls::BlsSignature,
    error::{Result, YourCoinError},
    BlsKeypair, Ledger,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const EPOCH: u64 = 16;
pub const LIMIT: usize = 32;
pub const PREPARE: &[u8] = b"YourCoin/prepare/v5";
pub const COMMIT: &[u8] = b"YourCoin/commit/v5";
const ACTION: &[u8] = b"YourCoin/validator/v5";

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Registry {
    pub keys: BTreeMap<usize, Vec<u8>>,
    pub committee: Vec<usize>,
    epoch: u64,
    previous: Vec<usize>,
    pub admitted: BTreeSet<usize>,
    pub exits: BTreeMap<usize, u64>,
    seed: [u8; 32],
    punished: BTreeSet<(usize, u64)>,
}
impl Registry {
    pub fn advance(&mut self, height: u64, output: &[u8]) -> Result<()> {
        self.seed = crate::utils::blake2b32(&[self.seed.as_slice(), output].concat())?;
        if height % EPOCH != 0 {
            return Ok(());
        }
        let mut ranked = Vec::new();
        for (&i, key) in &self.keys {
            if !self.exits.contains_key(&i) {
                ranked.push((
                    crate::utils::blake2b32(&[self.seed.as_slice(), key].concat())?,
                    i,
                ));
            }
        }
        ranked.sort_unstable();
        self.epoch = height / EPOCH;
        self.previous = std::mem::take(&mut self.committee);
        self.committee = ranked.into_iter().take(LIMIT).map(|(_, i)| i).collect();
        self.punished.retain(|&(_, h)| h > height - EPOCH);
        Ok(())
    }
}
fn bad() -> YourCoinError {
    YourCoinError::InvalidTx("invalid validator operation".into())
}
pub fn admission(cmd: &str, l: &Ledger) -> Result<Option<usize>> {
    let Some(v) = cmd.strip_prefix("admit_validator ") else {
        return Ok(None);
    };
    let i = v.parse::<usize>().map_err(|_| bad())?;
    let r = &l.chain.registry;
    if v != i.to_string()
        || i == 0
        || r.committee.is_empty()
        || l.account_pubkey_bytes(i).is_none()
        || r.keys.contains_key(&i)
        || r.admitted.contains(&i)
    {
        return Err(bad());
    }
    Ok(Some(i))
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Operation {
    Bond {
        amount: u64,
        key: Vec<u8>,
        proof: Vec<u8>,
    },
    Exit,
    Withdraw,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Action {
    pub account: usize,
    pub nonce: u64,
    pub op: Operation,
    pub sig: Vec<u8>,
}
impl Action {
    fn bytes(&self, chain: [u8; 32]) -> Vec<u8> {
        bincode::serialize(&(chain, self.account, self.nonce, &self.op))
            .expect("in-memory validator message")
    }
    pub fn new(
        chain: [u8; 32],
        account: usize,
        nonce: u64,
        op: Operation,
        key: &BlsKeypair,
    ) -> Self {
        let mut a = Self {
            account,
            nonce,
            op,
            sig: vec![],
        };
        a.sig = BlsSignature::sign(&key.secret, &a.bytes(chain), ACTION)
            .to_bytes()
            .to_vec();
        a
    }
    pub fn verify(&self, l: &Ledger) -> Result<()> {
        let i = self.account;
        let r = &l.chain.registry;
        if i == 0
            || self.nonce == u64::MAX
            || l.nonces
                .get(i)
                .ok_or_else(bad)?
                .load(std::sync::atomic::Ordering::SeqCst)
                != self.nonce
        {
            return Err(bad());
        }
        let pk = BlsKeypair::public_from_bytes(&l.account_pubkey_bytes(i).ok_or_else(bad)?)
            .ok_or_else(bad)?;
        if !BlsSignature::from_bytes(&self.sig)
            .is_some_and(|s| s.verify(&pk, &self.bytes(l.genesis_id()), ACTION))
        {
            return Err(bad());
        }
        match &self.op {
            Operation::Bond { amount, key, proof } => {
                if proof.is_empty()
                    || *amount < 10
                    || *amount > l.balances[i]
                    || !r.admitted.contains(&i)
                    || r.keys.len() >= 256
                    || r.keys.contains_key(&i)
                    || key.len() != 33
                    || !matches!(key[0], 2 | 3)
                    || r.keys.values().any(|k| k == key)
                {
                    return Err(bad());
                }
                #[cfg(target_arch = "wasm32")]
                return Err(bad());
                #[cfg(not(target_arch = "wasm32"))]
                crate::verify_with_context(key, i as u64, &l.genesis_id(), proof)?;
            }
            Operation::Exit
                if r.keys.contains_key(&i)
                    && !r.exits.contains_key(&i)
                    && r.keys.len() > r.exits.len() + 1 => {}
            Operation::Withdraw if r.exits.get(&i).is_some_and(|h| l.current_round >= *h) => {}
            _ => return Err(bad()),
        }
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn apply(&self, l: &mut Ledger) -> Result<()> {
        let i = self.account;
        match &self.op {
            Operation::Bond { amount, key, .. } => {
                l.stake(i, *amount)?;
                l.chain.registry.admitted.remove(&i);
                l.chain.registry.keys.insert(i, key.clone());
            }
            Operation::Exit => {
                let unlock = ((l.current_round.saturating_sub(1) / EPOCH) + 3)
                    .checked_mul(EPOCH)
                    .ok_or_else(bad)?;
                l.chain.registry.exits.insert(i, unlock);
            }
            Operation::Withdraw => {
                l.unstake(i, l.stakes[i])?;
                l.chain.registry.keys.remove(&i);
                l.chain.registry.exits.remove(&i);
            }
        }
        l.nonces[i].fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}
pub fn vote_bytes(
    pk: &blst::min_pk::PublicKey,
    chain: &[u8; 32],
    height: u64,
    view: u64,
    id: &[u8; 32],
) -> Vec<u8> {
    [
        pk.to_bytes().as_slice(),
        chain,
        &height.to_le_bytes(),
        &view.to_le_bytes(),
        id,
    ]
    .concat()
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Evidence {
    pub account: usize,
    pub height: u64,
    pub view: u64,
    pub commit: bool,
    pub ids: [[u8; 32]; 2],
    pub signatures: [Vec<u8>; 2],
}
impl Evidence {
    pub fn verify(&self, l: &Ledger) -> Result<()> {
        let i = self.account;
        let r = &l.chain.registry;
        if self.height == 0
            || self.height > l.current_round.saturating_add(1)
            || self.ids[0] == self.ids[1]
            || r.punished.contains(&(i, self.height))
        {
            return Err(bad());
        }
        let epoch = (self.height - 1) / EPOCH;
        let roster = if epoch == r.epoch {
            &r.committee
        } else if epoch + 1 == r.epoch {
            &r.previous
        } else {
            return Err(bad());
        };
        if !roster.contains(&i) || !r.keys.contains_key(&i) {
            return Err(bad());
        }
        let pk = BlsKeypair::public_from_bytes(&l.account_pubkey_bytes(i).ok_or_else(bad)?)
            .ok_or_else(bad)?;
        for (id, sig) in self.ids.iter().zip(&self.signatures) {
            if !BlsSignature::from_bytes(sig).is_some_and(|s| {
                s.verify(
                    &pk,
                    &vote_bytes(&pk, &l.genesis_id(), self.height, self.view, id),
                    if self.commit { COMMIT } else { PREPARE },
                )
            }) {
                return Err(bad());
            }
        }
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn apply(&self, l: &mut Ledger) -> Result<()> {
        if self.height > l.current_round {
            return Err(bad());
        }
        let stake = l.stakes[self.account];
        let penalty = if l.chain.registry.keys.len() == l.chain.registry.exits.len() + 1
            && !l.chain.registry.exits.contains_key(&self.account)
        {
            stake / 2
        } else {
            stake.div_ceil(2)
        };
        l.slash(self.account, penalty)?;
        let r = &mut l.chain.registry;
        if !r.exits.contains_key(&self.account) && r.keys.len() > r.exits.len() + 1 {
            r.exits
                .insert(self.account, (r.epoch + 3).saturating_mul(EPOCH));
        }
        r.punished.insert((self.account, self.height));
        Ok(())
    }
}
