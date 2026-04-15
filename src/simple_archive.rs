use crate::error::{Result, YourCoinError};
use futures::prelude::*;
use libp2p::{
    core::upgrade,
    identity,
    kad::{
        store::MemoryStore, Behaviour as Kademlia, Event as KademliaEvent, GetRecordOk,
        PutRecordOk, QueryId, QueryResult, Quorum, Record, RecordKey,
    },
    multiaddr::Multiaddr,
    noise,
    swarm::{Swarm, SwarmEvent},
    tcp, yamux, PeerId, SwarmBuilder, Transport,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// Handle to interact with [`SimpleArchive`].
#[derive(Clone)]
pub struct SimpleArchiveHandle {
    tx: mpsc::UnboundedSender<DhtCommand>,
}

impl SimpleArchiveHandle {
    pub async fn put(&self, key: RecordKey, value: Vec<u8>) -> Result<()> {
        let (resp_tx, resp_rx) = oneshot::channel();
        self.tx
            .send(DhtCommand::Put {
                key,
                value,
                resp: resp_tx,
            })
            .map_err(|_| YourCoinError::NetworkError("archive task closed".into()))?;
        resp_rx
            .await
            .unwrap_or_else(|_| Err(YourCoinError::NetworkError("archive task dropped".into())))
    }

    pub async fn get(&self, key: RecordKey) -> Result<Vec<u8>> {
        let (resp_tx, resp_rx) = oneshot::channel();
        self.tx
            .send(DhtCommand::Get { key, resp: resp_tx })
            .map_err(|_| YourCoinError::NetworkError("archive task closed".into()))?;
        resp_rx
            .await
            .unwrap_or_else(|_| Err(YourCoinError::NetworkError("archive task dropped".into())))
    }
}

/// Command sent to the `SimpleArchive` task.
pub enum DhtCommand {
    Put {
        key: RecordKey,
        value: Vec<u8>,
        resp: oneshot::Sender<Result<()>>,
    },
    Get {
        key: RecordKey,
        resp: oneshot::Sender<Result<Vec<u8>>>,
    },
}

const PENDING_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PENDING: usize = 1024;
type PendingGetSender = oneshot::Sender<Result<Vec<u8>>>;

/// A lightweight Kademlia-based storage running in the same process.
/// It spawns an event loop to handle put/get requests via channels.
pub struct SimpleArchive {
    swarm: Swarm<Kademlia<MemoryStore>>,
    cmd_rx: mpsc::UnboundedReceiver<DhtCommand>,
    pending_put: HashMap<QueryId, (Instant, oneshot::Sender<Result<()>>)>,
    pending_get: HashMap<QueryId, (Instant, PendingGetSender)>,
}

impl SimpleArchive {
    /// Create a new instance and return it along with a sender for commands.
    pub fn new(listen: Multiaddr, peers: Vec<Multiaddr>) -> (Self, SimpleArchiveHandle) {
        // reuse same identity across restarts
        let key_path = "archive.key";
        let id_keys = match std::fs::read(key_path) {
            Ok(bytes) => identity::Keypair::from_protobuf_encoding(&bytes)
                .unwrap_or_else(|_| identity::Keypair::generate_ed25519()),
            Err(_) => {
                let k = identity::Keypair::generate_ed25519();
                if let Ok(bytes) = k.to_protobuf_encoding() {
                    let _ = std::fs::write(key_path, &bytes);
                }
                k
            }
        };
        let peer_id = PeerId::from(id_keys.public());
        let noise_cfg = noise::Config::new(&id_keys).expect("noise config");
        let transport = tcp::tokio::Transport::new(tcp::Config::default().nodelay(true))
            .upgrade(upgrade::Version::V1)
            .authenticate(noise_cfg)
            .multiplex(yamux::Config::default())
            .boxed();

        let store = MemoryStore::new(peer_id);
        let kad = Kademlia::new(peer_id, store);
        let mut swarm = SwarmBuilder::with_existing_identity(id_keys)
            .with_tokio()
            .with_other_transport(|_| transport)
            .expect("transport")
            .with_behaviour(|_| kad)
            .expect("behaviour")
            .build();
        swarm.listen_on(listen).expect("listen");
        for addr in peers {
            let _ = swarm.dial(addr);
        }
        swarm.behaviour_mut().bootstrap().ok();

        let (tx, rx) = mpsc::unbounded_channel();
        (
            SimpleArchive {
                swarm,
                cmd_rx: rx,
                pending_put: HashMap::new(),
                pending_get: HashMap::new(),
            },
            SimpleArchiveHandle { tx },
        )
    }

    /// Main event loop. Spawn this on a tokio task.
    pub async fn run(mut self) {
        let mut cleanup_int = tokio::time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(DhtCommand::Put { key, value, resp }) => {
                            let rec = Record { key, value, publisher: None, expires: None };
                            match self.swarm.behaviour_mut().put_record(rec, Quorum::One) {
                                Ok(q) => { self.pending_put.insert(q, (Instant::now(), resp)); }
                                Err(e) => { let _ = resp.send(Err(YourCoinError::NetworkError(e.to_string()))); }
                            }
                        }
                        Some(DhtCommand::Get { key, resp }) => {
                            let q = self.swarm.behaviour_mut().get_record(key);
                            self.pending_get.insert(q, (Instant::now(), resp));
                        }
                        None => break,
                    }
                }
                event = self.swarm.select_next_some() => {
                    if let SwarmEvent::Behaviour(KademliaEvent::OutboundQueryProgressed { id, result, .. }) = event {
                        match result {
                            QueryResult::GetRecord(res) => {
                                if let Some((_, tx)) = self.pending_get.remove(&id) {
                                    match res {
                                        Ok(GetRecordOk::FoundRecord(r)) => { let _ = tx.send(Ok(r.record.value)); }
                                        Ok(GetRecordOk::FinishedWithNoAdditionalRecord { .. }) => { let _ = tx.send(Err(YourCoinError::ArchiveMissing("not found".into()))); }
                                        Err(e) => { let _ = tx.send(Err(YourCoinError::NetworkError(e.to_string()))); }
                                    }
                                }
                            }
                            QueryResult::PutRecord(res) => {
                                if let Some((_, tx)) = self.pending_put.remove(&id) {
                                    match res {
                                        Ok(PutRecordOk { .. }) => { let _ = tx.send(Ok(())); }
                                        Err(e) => { let _ = tx.send(Err(YourCoinError::NetworkError(e.to_string()))); }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ = cleanup_int.tick() => {
                    self.cleanup_pending();
                }
            }
        }
    }

    fn cleanup_pending(&mut self) {
        self.clean_put();
        self.clean_get();
    }

    fn clean_put(&mut self) {
        let now = Instant::now();
        let mut remove_ids = Vec::new();
        for (&id, (t, _)) in self.pending_put.iter() {
            if now.duration_since(*t) > PENDING_TIMEOUT {
                remove_ids.push(id);
            }
        }
        for id in remove_ids {
            if let Some((_, tx)) = self.pending_put.remove(&id) {
                let _ = tx.send(Err(YourCoinError::Timeout));
            }
        }
        while self.pending_put.len() > MAX_PENDING {
            if let Some((&oldest, _)) = self.pending_put.iter().min_by_key(|(_, (t, _))| *t) {
                if let Some((_, tx)) = self.pending_put.remove(&oldest) {
                    let _ = tx.send(Err(YourCoinError::Timeout));
                }
            } else {
                break;
            }
        }
    }

    fn clean_get(&mut self) {
        let now = Instant::now();
        let mut remove_ids = Vec::new();
        for (&id, (t, _)) in self.pending_get.iter() {
            if now.duration_since(*t) > PENDING_TIMEOUT {
                remove_ids.push(id);
            }
        }
        for id in remove_ids {
            if let Some((_, tx)) = self.pending_get.remove(&id) {
                let _ = tx.send(Err(YourCoinError::Timeout));
            }
        }
        while self.pending_get.len() > MAX_PENDING {
            if let Some((&oldest, _)) = self.pending_get.iter().min_by_key(|(_, (t, _))| *t) {
                if let Some((_, tx)) = self.pending_get.remove(&oldest) {
                    let _ = tx.send(Err(YourCoinError::Timeout));
                }
            } else {
                break;
            }
        }
    }
}
