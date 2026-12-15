use crate::bls::{BlsKeypair, BlsSignature};
use crate::error::{Result, YourCoinError};
use crate::ledger::Ledger;
use crate::witness::{Witness, WitnessBatch};
use serde::{Deserialize, Serialize};

/// Maximum number of subsequent block heights that may include a signed spend.
pub const TRANSFER_WINDOW: u64 = 16;

/// Transfer transaction
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferTx {
    pub from: usize,
    pub to: usize,
    pub amt: u64,
    pub nonce: u64,
    pub fee: u64,
    pub signed_at: u64,
    pub pi_in: Vec<u8>,
    pub pi_out: Vec<u8>,
    pub sig: Vec<u8>,
}

impl TransferTx {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ledger: &Ledger,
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
        let fee = ledger.config.min_fee;
        let signed_at = ledger.current_round;
        let msg = Self::serialize_for_sign(ledger, fee, from, to, amt, nonce, signed_at)?;
        let sig = BlsSignature::sign(&keypair.secret, &msg, crate::bls::DST_TX_SIG)
            .to_bytes()
            .to_vec();
        Ok(Self {
            from,
            to,
            amt,
            nonce,
            fee,
            signed_at,
            pi_in,
            pi_out,
            sig,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn serialize_for_sign(
        ledger: &Ledger,
        fee: u64,
        from: usize,
        to: usize,
        amt: u64,
        nonce: u64,
        signed_at: u64,
    ) -> Result<Vec<u8>> {
        let recipient = ledger.account_pubkey_bytes(to).unwrap_or_default();
        let tuple = (
            b"transfer/v5",
            ledger.genesis_id,
            from,
            to,
            recipient,
            amt,
            fee,
            nonce,
            signed_at,
        );
        bincode::serialize(&tuple).map_err(|e| YourCoinError::SerializeError(e.to_string()))
    }

    // Witnesses are replaceable evidence, never part of the spending authority.
    fn authorize(&self, ledger: &Ledger) -> Result<()> {
        if ledger.current_round < self.signed_at
            || ledger.current_round - self.signed_at > TRANSFER_WINDOW
        {
            return Err(YourCoinError::InvalidTx(
                "transfer outside signed height window".into(),
            ));
        }
        if self.from >= ledger.balances.len() {
            return Err(YourCoinError::InvalidAccount);
        }
        if self.to >= ledger.balances.len()
            || self.to == 0
            || ledger
                .account_pubkey_bytes(self.to)
                .and_then(|p| blst::min_pk::PublicKey::key_validate(&p).ok())
                .is_none()
        {
            return Err(YourCoinError::InvalidAccount);
        }
        if self.fee != ledger.config.min_fee || self.nonce == u64::MAX {
            return Err(YourCoinError::InvalidTx(
                "wrong fee or exhausted nonce".into(),
            ));
        }
        if self.from == self.to || self.amt == 0 {
            return Err(YourCoinError::InvalidTx("empty or self transfer".into()));
        }
        let msg = Self::serialize_for_sign(
            ledger,
            self.fee,
            self.from,
            self.to,
            self.amt,
            self.nonce,
            self.signed_at,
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

    /// Rebuild both openings without access to any private key. Only used by
    /// the pending pool. Consensus must reject invalid proofs as received.
    pub fn refresh_witnesses(&mut self, ledger: &Ledger) -> Result<()> {
        self.authorize(ledger)?;
        let mut next = ledger.clone();
        next.pay(self.from, self.to, self.amt, self.fee)?;
        let input = Witness::from_proof(&ledger.gen_witness(self.from)?, self.from)?.to_bytes()?;
        let output = WitnessBatch::new(vec![
            Witness::from_proof(&next.gen_witness(self.from)?, self.from)?,
            Witness::from_proof(&next.gen_witness(self.to)?, self.to)?,
        ])
        .to_bytes()?;
        self.pi_in = input;
        self.pi_out = output;
        Ok(())
    }

    pub fn verify(&self, ledger: &Ledger) -> Result<()> {
        self.authorize(ledger)?;
        let old_bal = ledger.balances[self.from];
        let witness = Witness::from_bytes(&self.pi_in)?;
        if witness.account_idx != self.from {
            return Err(YourCoinError::InvalidWitness);
        }
        let proof = witness.to_proof()?;
        if !ledger.verify_witness(self.from, old_bal, &proof)? {
            return Err(YourCoinError::InvalidWitness);
        }
        let mut tmp_ledger = ledger.clone();
        tmp_ledger.pay(self.from, self.to, self.amt, self.fee)?;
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
    pub fn new(chain: [u8; 32], proposer: usize, cmd: String, keypair: &BlsKeypair) -> Self {
        Self::for_epoch(chain, proposer, 0, cmd, keypair)
    }

    fn message(chain: [u8; 32], proposer: usize, epoch: u64, cmd: &str) -> Vec<u8> {
        [
            b"governance/v5".as_slice(),
            &chain,
            (proposer as u64).to_le_bytes().as_slice(),
            &epoch.to_le_bytes(),
            cmd.as_bytes(),
        ]
        .concat()
    }

    pub fn for_epoch(
        chain: [u8; 32],
        proposer: usize,
        epoch: u64,
        cmd: String,
        keypair: &BlsKeypair,
    ) -> Self {
        let sig = BlsSignature::sign(
            &keypair.secret,
            &Self::message(chain, proposer, epoch, &cmd),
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
    pub fn verify(&self, chain: [u8; 32], pk_bytes: &[u8]) -> Result<()> {
        let pk =
            BlsKeypair::public_from_bytes(pk_bytes).ok_or(YourCoinError::InvalidBlsSignature)?;
        let sig = BlsSignature::from_bytes(&self.sig).ok_or(YourCoinError::InvalidBlsSignature)?;
        if !sig.verify(
            &pk,
            &Self::message(chain, self.proposer, self.epoch, &self.cmd),
            crate::bls::DST_GOV_SIG,
        ) {
            return Err(YourCoinError::InvalidBlsSignature);
        }
        Ok(())
    }
}

/// Proof of possession. New accounts start empty and have no governance vote.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Registration {
    pub public_key: Vec<u8>,
    pub sig: Vec<u8>,
}
impl Registration {
    const DOMAIN: &'static [u8] = b"YourCoin/register/v5";
    pub fn new(chain: [u8; 32], key: &BlsKeypair) -> Self {
        let public_key = key.public_bytes().to_vec();
        let msg = [chain.as_slice(), &public_key].concat();
        let sig = BlsSignature::sign(&key.secret, &msg, Self::DOMAIN)
            .to_bytes()
            .to_vec();
        Self { public_key, sig }
    }
    fn verify(&self, ledger: &Ledger) -> Result<()> {
        let pk = blst::min_pk::PublicKey::key_validate(&self.public_key)
            .map_err(|_| YourCoinError::InvalidAccount)?;
        if self.public_key != pk.to_bytes()
            || ledger.owners.len() != ledger.balances.len()
            || ledger.owners.len() >= ledger.capacity()
            || ledger.owners.contains(&hex::encode(&self.public_key))
        {
            return Err(YourCoinError::InvalidAccount);
        }
        let msg = [ledger.genesis_id.as_slice(), &self.public_key].concat();
        if !BlsSignature::from_bytes(&self.sig).is_some_and(|s| s.verify(&pk, &msg, Self::DOMAIN)) {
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
    Register(Registration),
    Validator(crate::validators::Action),
    Evidence(crate::validators::Evidence),
}

impl Tx {
    /// Keep pool entries valid for the next proposal. Never call during block replay.
    pub fn refresh_pending(&mut self, ledger: &Ledger) -> Result<()> {
        match self {
            Self::Transfer(t) => {
                if ledger.current_round >= t.signed_at.saturating_add(TRANSFER_WINDOW) {
                    return Err(YourCoinError::InvalidTx("expired transfer".into()));
                }
                t.refresh_witnesses(ledger)
            }
            _ => self.verify(ledger),
        }
    }

    pub fn signature(&self) -> &[u8] {
        match self {
            Self::Transfer(t) => &t.sig,
            Self::Gov(g) => &g.sig,
            Self::Validator(a) => &a.sig,
            Self::Evidence(e) => &e.signatures[0],
            Self::Register(r) => &r.sig,
        }
    }
    pub fn enqueue(&self, pool: &mut std::collections::VecDeque<Self>) -> bool {
        if pool.len() >= 1024 || pool.iter().any(|t| t.signature() == self.signature()) {
            return false;
        }
        pool.push_back(self.clone());
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ledger: &Ledger,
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
            ledger, from, to, amt, nonce, pi_in, out_from, out_to, keypair,
        )?))
    }

    #[allow(dead_code)]
    pub fn verify(&self, ledger: &Ledger) -> Result<()> {
        match self {
            Tx::Validator(a) => a.verify(ledger),
            Tx::Evidence(e) => e.verify(ledger),
            Tx::Register(r) => r.verify(ledger),
            Tx::Transfer(tx) => tx.verify(ledger),
            Tx::Gov(g) => {
                if g.proposer >= ledger.config.initial_balances.len()
                    || g.proposer >= ledger.balances.len()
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
                g.verify(ledger.genesis_id, &pk)?;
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
                if crate::validators::admission(&g.cmd, ledger)?.is_some() {
                    return Ok(());
                }
                ledger.config.clone().apply_command(&g.cmd)
            }
        }
    }
}
