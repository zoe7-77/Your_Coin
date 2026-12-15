#[cfg(not(target_arch = "wasm32"))]
pub mod block;
pub mod bls;
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
pub mod consensus;
pub mod error;
#[cfg(not(target_arch = "wasm32"))]
pub mod gui;
pub mod ledger;
#[cfg(not(target_arch = "wasm32"))]
pub mod monitor;
#[cfg(not(target_arch = "wasm32"))]
pub mod p2p;
#[cfg(not(target_arch = "wasm32"))]
pub mod registration;
#[cfg(not(target_arch = "wasm32"))]
pub mod rpc;
#[cfg(not(target_arch = "wasm32"))]
pub mod simple_archive;
#[cfg(not(target_arch = "wasm32"))]
pub mod storage;
pub mod tx;
pub mod utils;
#[cfg(not(target_arch = "wasm32"))]
pub mod vrf;
pub mod wallet_snapshot;
#[cfg(target_arch = "wasm32")]
pub mod wasm_wallet;
pub mod witness;
pub mod witness_cache;

// Re-export commonly used structs for convenience
#[cfg(not(target_arch = "wasm32"))]
pub use block::{
    aggregate_block_signatures, elect_proposer, verify_block_header, BlockHeader, BlockVerifyError,
};
pub use bls::BlsKeypair;
pub use config::Config;
#[cfg(not(target_arch = "wasm32"))]
pub use consensus::{apply_transactions, run_multi_node, run_single_node};
#[cfg(not(target_arch = "wasm32"))]
pub use gui::run_wallet_gui;
pub use ledger::Ledger;
#[cfg(not(target_arch = "wasm32"))]
pub use registration::RegistrationTracker;
#[cfg(not(target_arch = "wasm32"))]
pub use rpc::start_rpc_server;
#[cfg(not(target_arch = "wasm32"))]
pub use simple_archive::{DhtCommand, SimpleArchive};
#[cfg(not(target_arch = "wasm32"))]
pub use storage::Storage;
pub use tx::Tx;
#[cfg(not(target_arch = "wasm32"))]
pub use vrf::{prove_with_context, verify_with_context, VrfReplayDetector};
#[cfg(target_arch = "wasm32")]
pub use wasm_wallet::*;
pub use witness::Witness;
pub use witness_cache::WitnessCache;
pub mod validators;
