//! In-memory demonstration. No filesystem, node credentials or network state.
use crate::{BlsKeypair, Config, Ledger, Tx, Witness};
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use wasm_bindgen::prelude::*;

const SENDER: usize = 1;

struct Wallet {
    key: BlsKeypair,
    ledger: Ledger,
}

thread_local! {
    static WALLET: RefCell<Option<Wallet>> = const { RefCell::new(None) };
}

fn with_wallet<T>(f: impl FnOnce(&mut Wallet) -> Result<T, JsError>) -> Result<T, JsError> {
    WALLET.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let key = BlsKeypair::generate()?;
            let mut cfg = Config::default();
            cfg.initial_balances[SENDER].0 = hex::encode(key.public_bytes());
            let balances = cfg
                .initial_balances
                .iter()
                .map(|(_, value)| *value)
                .collect();
            let ledger = Ledger::new(balances, &cfg)?;
            *slot = Some(Wallet { key, ledger });
        }
        f(slot.as_mut().unwrap())
    })
}

#[wasm_bindgen]
pub fn wallet_pubkey() -> Result<String, JsError> {
    with_wallet(|w| Ok(hex::encode(w.key.public_bytes())))
}

#[wasm_bindgen]
pub fn balance_of(idx: usize) -> Result<u64, JsError> {
    with_wallet(|w| {
        w.ledger
            .balances
            .get(idx)
            .copied()
            .ok_or_else(|| JsError::new("Unknown account"))
    })
}

#[wasm_bindgen]
pub fn transfer(to: usize, amt: u64) -> Result<Vec<u8>, JsError> {
    with_wallet(|w| {
        if to == SENDER || to == Ledger::GENESIS_INDEX || amt == 0 {
            return Err(JsError::new(
                "Choose another non-genesis account and a positive amount",
            ));
        }
        let ledger = &w.ledger;
        let nonce = ledger.nonces[SENDER].load(Ordering::SeqCst);
        let input = Witness::from_proof(&ledger.gen_witness(SENDER)?, SENDER)?.to_bytes()?;
        let mut next = ledger.clone();
        next.transfer(SENDER, to, amt)?;
        let from_proof = Witness::from_proof(&next.gen_witness(SENDER)?, SENDER)?;
        let to_proof = Witness::from_proof(&next.gen_witness(to)?, to)?;
        let tx = Tx::new(
            ledger, SENDER, to, amt, nonce, input, from_proof, to_proof, &w.key,
        )?;
        tx.verify(ledger)?;
        let bytes = bincode::serialize(&tx)?;
        next.nonces[SENDER].fetch_add(1, Ordering::SeqCst);
        w.ledger = next;
        Ok(bytes)
    })
}

/// A real account is never backed by the demo's generated key.
#[wasm_bindgen]
pub struct NodeWallet {
    key: BlsKeypair,
}

#[derive(serde::Deserialize)]
struct Snapshot {
    chain_id: [u8; 32],
    fee: u64,
    balances: Vec<u64>,
    accounts: Vec<String>,
    nonces: Vec<u64>,
    commitment: String,
    kzg_hash: String,
}

#[wasm_bindgen]
impl NodeWallet {
    #[wasm_bindgen(constructor)]
    pub fn new(secret: &str) -> Result<NodeWallet, JsError> {
        let mut bytes = zeroize::Zeroizing::new([0u8; 32]);
        hex::decode_to_slice(secret.trim(), bytes.as_mut())
            .map_err(|_| JsError::new("私钥应为 64 位十六进制字符"))?;
        Ok(Self {
            key: BlsKeypair::from_bytes(&*bytes)?,
        })
    }

    pub fn public_key(&self) -> String {
        hex::encode(self.key.public_bytes())
    }

    pub fn register(&self, json: &str) -> Result<String, JsError> {
        let s: Snapshot = serde_json::from_str(json)?;
        Ok(serde_json::to_string(&crate::tx::Registration::new(
            s.chain_id, &self.key,
        ))?)
    }

    // Parse the original JSON in Rust to preserve the exact 64-bit balance and nonce.
    pub fn sign(&self, json: &str, from: usize, to: usize, amount: u64) -> Result<String, JsError> {
        use ark_serialize::CanonicalSerialize;
        let s: Snapshot = serde_json::from_str(json)?;
        let mut cfg = Config::default();
        if s.kzg_hash != cfg.kzg_params_hash
            || s.balances.len() != s.nonces.len()
            || from == 0
            || from >= s.balances.len()
            || from == to
            || to == 0
            || to >= s.balances.len()
            || amount == 0
            || s.accounts.get(from).map(String::as_str) != Some(self.public_key().as_str())
        {
            return Err(JsError::new("账户、金额或节点参数不匹配"));
        }
        cfg.initial_balances = s
            .accounts
            .into_iter()
            .zip(s.balances.iter().copied())
            .collect();
        cfg.min_fee = s.fee;
        let mut ledger = Ledger::new(s.balances, &cfg)?;
        ledger.genesis_id = s.chain_id;
        let mut root = Vec::new();
        ledger
            .commitment
            .serialize_uncompressed(&mut root)
            .map_err(|_| JsError::new("承诺编码失败"))?;
        if hex::encode(root) != s.commitment {
            return Err(JsError::new("节点余额与承诺不一致"));
        }
        let nonce = s.nonces[from];
        ledger.nonces[from].store(nonce, Ordering::SeqCst);
        let input = Witness::from_proof(&ledger.gen_witness(from)?, from)?.to_bytes()?;
        let mut next = ledger.clone();
        next.pay(from, to, amount, s.fee)?;
        let tx = Tx::new(
            &ledger,
            from,
            to,
            amount,
            nonce,
            input,
            Witness::from_proof(&next.gen_witness(from)?, from)?,
            Witness::from_proof(&next.gen_witness(to)?, to)?,
            &self.key,
        )?;
        tx.verify(&ledger)?;
        let Tx::Transfer(t) = tx else { unreachable!() };
        Ok(serde_json::to_string(&t)?)
    }
}
