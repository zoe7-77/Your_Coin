pub mod block;
pub mod bls;
pub mod config;
pub mod consensus;
pub mod error;
#[cfg(not(target_arch = "wasm32"))]
pub mod gui;
pub mod ledger;
pub mod monitor;
pub mod p2p;
pub mod registration;
pub mod rpc;
pub mod simple_archive;
pub mod storage;
pub mod tx;
pub mod utils;
pub mod vrf;
#[cfg(target_arch = "wasm32")]
pub mod wasm_wallet;
pub mod witness;
pub mod witness_cache;

// Re-export commonly used structs for convenience
pub use block::{
    aggregate_block_signatures, elect_proposer, verify_block_header, BlockHeader, BlockVerifyError,
};
pub use bls::BlsKeypair;
pub use config::Config;
pub use consensus::{apply_transactions, run_multi_node, run_single_node};
#[cfg(not(target_arch = "wasm32"))]
pub use gui::run_wallet_gui;
pub use ledger::Ledger;
pub use registration::RegistrationTracker;
pub use rpc::start_rpc_server;
pub use simple_archive::{DhtCommand, SimpleArchive};
pub use storage::Storage;
pub use tx::Tx;
pub use vrf::{prove_with_context, verify_with_context, VrfReplayDetector};
#[cfg(target_arch = "wasm32")]
pub use wasm_wallet::*;
pub use witness::Witness;
pub use witness_cache::WitnessCache;
