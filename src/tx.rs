use crate::bls::{BlsKeypair, BlsSignature};
use crate::error::{Result, YourCoinError};
use crate::ledger::Ledger;
use crate::witness::{Witness, WitnessBatch};
use serde::{Deserialize, Serialize};

/// Transfer transaction
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferTx {
    pub from: usize,
    pub to: usize,
    pub amt: u64,
    pub nonce: u64,
    pub pi_in: Vec<u8>,
    pub pi_out: Vec<u8>,
    pub sig: Vec<u8>,
}

impl TransferTx {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        from: usize,
        to: usize,
        amt: u64,
        nonce: u64,
        pi_in: Vec<u8>,
        out_from: Witness,
        out_to: Witness,
        keypair: &BlsKeypair,
    ) -> Result<Self> {
        let batch = WitnessBatch::new(vec![out_from, out_to]);
        let pi_out = batch.to_bytes()?;
        let msg = TransferTx::serialize_for_sign(from, to, amt, nonce, &pi_in, &pi_out)?;
        let sig = BlsSignature::sign(&keypair.secret, &msg, crate::bls::DST_TX_SIG)
            .to_bytes()
            .to_vec();
        Ok(Self {
            from,
            to,
            amt,
            nonce,
            pi_in,
            pi_out,
            sig,
        })
    }

    pub fn serialize_for_sign(
        from: usize,
        to: usize,
        amt: u64,
        nonce: u64,
        pi_in: &[u8],
        pi_out: &[u8],
    ) -> Result<Vec<u8>> {
        let tuple = (from, to, amt, nonce, pi_in, pi_out);
        bincode::serialize(&tuple).map_err(|e| YourCoinError::SerializeError(e.to_string()))
    }

    pub fn verify(&self, ledger: &Ledger) -> Result<()> {
        if self.from >= ledger.balances.len() {
            return Err(YourCoinError::InvalidAccount);
        }
        if self.from == self.to || self.amt == 0 {
            return Err(YourCoinError::InvalidTx("empty or self transfer".into()));
        }
        let msg = Self::serialize_for_sign(
            self.from,
            self.to,
            self.amt,
            self.nonce,
            &self.pi_in,
            &self.pi_out,
        )?;
        let pk_bytes = ledger
            .account_pubkey_bytes(self.from)
            .ok_or(YourCoinError::InvalidBlsSignature)?;
        let pk =
            BlsKeypair::public_from_bytes(&pk_bytes).ok_or(YourCoinError::InvalidBlsSignature)?;
        let sig = BlsSignature::from_bytes(&self.sig).ok_or(YourCoinError::InvalidBlsSignature)?;
        if !sig.verify(&pk, &msg, crate::bls::DST_TX_SIG) {
            return Err(YourCoinError::InvalidBlsSignature);
        }

        let old_bal = ledger.balances[self.from];
        let witness = Witness::from_bytes(&self.pi_in)?;
        let proof = witness.to_proof()?;
        if !ledger.verify_witness(self.from, old_bal, &proof)? {
            return Err(YourCoinError::InvalidWitness);
        }
        let mut tmp_ledger = ledger.clone();
        tmp_ledger.transfer(self.from, self.to, self.amt)?;
        let batch = WitnessBatch::from_bytes(&self.pi_out)?;
        if batch.witnesses.len() != 2 {
            return Err(YourCoinError::InvalidWitness);
        }
        let out_from = &batch.witnesses[0];
        let out_to = &batch.witnesses[1];
        if out_from.account_idx != self.from || out_to.account_idx != self.to {
            return Err(YourCoinError::InvalidWitness);
        }
        let proof_from = out_from.to_proof()?;
        let bal_from = tmp_ledger.balances[self.from];
        if !tmp_ledger.verify_witness(self.from, bal_from, &proof_from)? {
            return Err(YourCoinError::InvalidWitness);
        }
        let proof_to = out_to.to_proof()?;
        let bal_to = tmp_ledger.balances[self.to];
        if !tmp_ledger.verify_witness(self.to, bal_to, &proof_to)? {
            return Err(YourCoinError::InvalidWitness);
        }
        let nonce_cell = ledger
            .nonces
            .get(self.from)
            .ok_or(YourCoinError::InvalidNonce)?;
        let cur = nonce_cell.load(std::sync::atomic::Ordering::SeqCst);
        if cur != self.nonce {
            return Err(YourCoinError::InvalidNonce);
        }
        Ok(())
    }
}

/// Governance proposal transaction
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovProposal {
    pub proposer: usize,
    pub epoch: u64,
    pub cmd: String,
    pub sig: Vec<u8>,
}

impl GovProposal {
    pub fn new(proposer: usize, cmd: String, keypair: &BlsKeypair) -> Self {
        Self::for_epoch(proposer, 0, cmd, keypair)
    }

    fn message(proposer: usize, epoch: u64, cmd: &str) -> Vec<u8> {
        [
            (proposer as u64).to_le_bytes().as_slice(),
            &epoch.to_le_bytes(),
            cmd.as_bytes(),
        ]
        .concat()
    }

    pub fn for_epoch(proposer: usize, epoch: u64, cmd: String, keypair: &BlsKeypair) -> Self {
        let sig = BlsSignature::sign(
            &keypair.secret,
            &Self::message(proposer, epoch, &cmd),
            crate::bls::DST_GOV_SIG,
        )
        .to_bytes()
        .to_vec();
        Self {
            proposer,
            epoch,
            cmd,
            sig,
        }
    }

    #[allow(dead_code)]
    pub fn verify(&self, pk_bytes: &[u8]) -> Result<()> {
        let pk =
            BlsKeypair::public_from_bytes(pk_bytes).ok_or(YourCoinError::InvalidBlsSignature)?;
        let sig = BlsSignature::from_bytes(&self.sig).ok_or(YourCoinError::InvalidBlsSignature)?;
        if !sig.verify(
            &pk,
            &Self::message(self.proposer, self.epoch, &self.cmd),
            crate::bls::DST_GOV_SIG,
        ) {
            return Err(YourCoinError::InvalidBlsSignature);
        }
        Ok(())
    }
}

/// Top level transaction enum
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Tx {
    Transfer(TransferTx),
    Gov(GovProposal),
}

impl Tx {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        from: usize,
        to: usize,
        amt: u64,
        nonce: u64,
        pi_in: Vec<u8>,
        out_from: Witness,
        out_to: Witness,
        keypair: &BlsKeypair,
    ) -> Result<Self> {
        Ok(Tx::Transfer(TransferTx::new(
            from, to, amt, nonce, pi_in, out_from, out_to, keypair,
        )?))
    }

    #[allow(dead_code)]
    pub fn verify(&self, ledger: &Ledger) -> Result<()> {
        match self {
            Tx::Transfer(tx) => tx.verify(ledger),
            Tx::Gov(g) => {
                if g.proposer >= ledger.balances.len()
                    || g.epoch != ledger.governance.epoch
                    || g.epoch == u64::MAX
                {
                    return Err(YourCoinError::InvalidTx(
                        "unknown voter or stale epoch".into(),
                    ));
                }
                if g.cmd.len() > 128
                    || g.cmd.split_whitespace().collect::<Vec<_>>().join(" ") != g.cmd
                {
                    return Err(YourCoinError::InvalidTx("invalid command".into()));
                }
                let pk = ledger
                    .account_pubkey_bytes(g.proposer)
                    .ok_or(YourCoinError::InvalidAccount)?;
                g.verify(&pk)?;
                let voter = BlsKeypair::public_from_bytes(&pk)
                    .ok_or(YourCoinError::InvalidAccount)?
                    .to_bytes();
                if ledger
                    .governance
                    .pending
                    .get(&g.cmd)
                    .is_some_and(|seen| seen.contains(voter.as_slice()))
                {
                    return Err(YourCoinError::InvalidTx("duplicate vote".into()));
                }
                ledger.config.clone().apply_command(&g.cmd)
            }
        }
    }
}
