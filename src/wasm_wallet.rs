use lazy_static::lazy_static;
use std::sync::Mutex;
use wasm_bindgen::prelude::*;

use crate::{BlsKeypair, Config, Ledger, Tx, Witness, WitnessCache};

lazy_static! {
    static ref LEDGER: Mutex<Ledger> = {
        let cfg = Config::try_load("config.toml");
        let balances: Vec<u64> = cfg.initial_balances.iter().map(|(_, amt)| *amt).collect();
        Mutex::new(Ledger::new(balances, &cfg).expect("init ledger"))
    };
    static ref KEYPAIR: BlsKeypair = BlsKeypair::generate().expect("keygen");
    static ref CACHE: Mutex<WitnessCache> = Mutex::new(WitnessCache::default());
}

#[wasm_bindgen]
pub fn wallet_pubkey() -> String {
    hex::encode(KEYPAIR.public_bytes())
}

#[wasm_bindgen]
pub fn balance_of(idx: usize) -> Result<u64, JsError> {
    let ledger = LEDGER
        .lock()
        .map_err(|_| JsError::new("ledger lock poisoned"))?;
    Ok(ledger.balances.get(idx).copied().unwrap_or(0))
}

#[wasm_bindgen]
pub fn transfer(to: usize, amt: u64) -> Result<Vec<u8>, JsError> {
    let from_idx = 0; // demo: use first account
    let ledger = LEDGER
        .lock()
        .map_err(|_| JsError::new("ledger lock poisoned"))?;
    if ledger.balances.get(from_idx).copied().unwrap_or(0) < amt {
        return Err(JsError::new("insufficient balance"));
    }
    let (nonce, pi_in) = {
        let mut cache = CACHE
            .lock()
            .map_err(|_| JsError::new("cache lock poisoned"))?;
        let nonce = ledger.nonces[from_idx].load(std::sync::atomic::Ordering::SeqCst);
        let w = cache
            .get(&ledger, from_idx)
            .map_err(|e| JsError::new(&e.to_string()))?
            .to_bytes();
        (nonce, w)
    };
    let mut tmp = ledger.clone();
    let new_from = tmp.balances[from_idx] - amt;
    let new_to = if to < tmp.balances.len() {
        tmp.balances[to] + amt
    } else {
        amt
    };
    tmp
        .batch_update(&[from_idx, to], &[new_from, new_to])
        .map_err(|e| JsError::new(&e.to_string()))?;
    let out_from = Witness::from_proof(
        &tmp
            .gen_witness(from_idx)
            .map_err(|e| JsError::new(&e.to_string()))?,
        from_idx,
    )
    .map_err(|e| JsError::new(&e.to_string()))?;
    let out_to = Witness::from_proof(
        &tmp
            .gen_witness(to)
            .map_err(|e| JsError::new(&e.to_string()))?,
        to,
    )
    .map_err(|e| JsError::new(&e.to_string()))?;
    let tx = Tx::new(from_idx, to, amt, nonce, pi_in, out_from, out_to, &KEYPAIR)
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(bincode::serialize(&tx).map_err(|e| JsError::new(&e.to_string()))?)

}
