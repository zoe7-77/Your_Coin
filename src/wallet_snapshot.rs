//! Snapshot signer shared by the browser and the offline binary.
//! A commitment consistency check does not authenticate a remote chain head.
use crate::{tx::TransferTx, BlsKeypair, Config, Ledger, Witness};
use anyhow::{ensure, Result};
use ark_serialize::CanonicalSerialize;
use std::sync::atomic::Ordering;

#[derive(serde::Deserialize)]
pub struct Snapshot {
    height: u64,
    fee_display: String,
    chain_id: [u8; 32],
    fee: u64,
    balances: Vec<u64>,
    accounts: Vec<String>,
    nonces: Vec<u64>,
    commitment: String,
    kzg_hash: String,
}

impl Snapshot {
    pub fn chain_id(&self) -> [u8; 32] {
        self.chain_id
    }

    /// Pin both public keys and the exact spend terms outside the snapshot.
    pub fn sign_offline(
        self,
        key: &BlsKeypair,
        recipient: &str,
        amount: u64,
        fee: u64,
        config: &Config,
    ) -> Result<TransferTx> {
        let index = |owner: &str| {
            self.accounts
                .iter()
                .position(|s| s == owner)
                .ok_or_else(|| anyhow::anyhow!("account not registered"))
        };
        let from = index(&hex::encode(key.public_bytes()))?;
        let to = index(&recipient.to_ascii_lowercase())?;
        ensure!(fee == self.fee, "fee differs from the authorized fee");
        self.sign(key, from, to, amount, Some(config))
    }

    pub(crate) fn sign(
        self,
        key: &BlsKeypair,
        from: usize,
        to: usize,
        amount: u64,
        trusted: Option<&Config>,
    ) -> Result<TransferTx> {
        let mut cfg = trusted.cloned().unwrap_or_default();
        if let Some(local) = trusted {
            local.validate_genesis()?;
            ensure!(self.chain_id == local.genesis_id(), "wrong network");
            for (i, (pk, _)) in local.initial_balances.iter().enumerate() {
                ensure!(
                    self.accounts.get(i) == Some(&pk.to_ascii_lowercase()),
                    "genesis owner mismatch"
                );
            }
        }
        ensure!(
            self.kzg_hash == cfg.kzg_params_hash && self.fee_display == self.fee.to_string(),
            "parameter mismatch"
        );
        ensure!(
            self.balances.len() == self.accounts.len() && self.balances.len() == self.nonces.len(),
            "incomplete snapshot"
        );
        ensure!(
            from > 0
                && to > 0
                && to < self.accounts.len()
                && from != to
                && amount > 0
                && self.accounts.get(from) == Some(&hex::encode(key.public_bytes())),
            "invalid transfer accounts or amount"
        );
        cfg.initial_balances = self
            .accounts
            .into_iter()
            .zip(self.balances.iter().copied())
            .collect();
        cfg.min_fee = self.fee;
        cfg.validate_genesis()?;
        let mut ledger = Ledger::new(self.balances, &cfg)?;
        ledger.genesis_id = self.chain_id;
        ledger.set_current_round(self.height);
        let mut root = Vec::new();
        ledger
            .commitment
            .serialize_uncompressed(&mut root)
            .map_err(|_| anyhow::anyhow!("commitment encoding failed"))?;
        ensure!(
            hex::encode(root) == self.commitment,
            "balance commitment mismatch"
        );
        let nonce = self.nonces[from];
        ledger.nonces[from].store(nonce, Ordering::SeqCst);
        let input = Witness::from_proof(&ledger.gen_witness(from)?, from)?.to_bytes()?;
        let mut next = ledger.clone();
        next.pay(from, to, amount, self.fee)?;
        let tx = TransferTx::new(
            &ledger,
            from,
            to,
            amount,
            nonce,
            input,
            Witness::from_proof(&next.gen_witness(from)?, from)?,
            Witness::from_proof(&next.gen_witness(to)?, to)?,
            key,
        )?;
        tx.verify(&ledger)?;
        Ok(tx)
    }
}
