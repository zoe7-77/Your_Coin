use futures::StreamExt;
use libp2p::{swarm::SwarmEvent, Multiaddr};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};
use your_coin::{
    consensus::run_persistent_committee, p2p::P2PNode, tx::GovProposal, vrf::VrfKeypair,
    BlsKeypair, Config, Ledger, Storage, Tx,
};

struct Peer {
    addr: Multiaddr,
    ledger: Arc<RwLock<Ledger>>,
    queue: Arc<Mutex<VecDeque<Tx>>>,
    task: JoinHandle<()>,
}

impl Peer {
    async fn start(
        i: usize,
        cfg: &Config,
        keys: &[BlsKeypair],
        storage: Storage,
        addrs: &[Multiaddr],
    ) -> Self {
        let balances = cfg.initial_balances.iter().map(|entry| entry.1).collect();
        let ledger = Arc::new(RwLock::new(
            Ledger::new_with_store(balances, Some(&storage), cfg).unwrap(),
        ));
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let mut node =
            P2PNode::ephemeral("/ip4/127.0.0.1/tcp/0".parse().unwrap(), cfg.gossip_params())
                .unwrap();
        let addr = loop {
            if let Some(SwarmEvent::NewListenAddr { address, .. }) = node.swarm.next().await {
                break address;
            }
        };
        for remote in addrs {
            node.dial(remote.clone()).unwrap();
        }
        let signer = keys[i].clone();
        let vrf = VrfKeypair::for_validator(&signer).unwrap();
        let committee: Vec<_> = keys.iter().map(|k| k.public).collect();
        let chain = ledger.clone();
        let pool = queue.clone();
        let task = tokio::spawn(async move {
            run_persistent_committee(
                node,
                chain,
                pool,
                signer,
                vrf,
                i + 1,
                &committee,
                None,
                None,
                Some(storage),
            )
            .await
            .unwrap();
        });
        Self {
            addr,
            ledger,
            queue,
            task,
        }
    }

    fn enqueue(&self, keys: &[BlsKeypair], epoch: u64) {
        let id = self.ledger.read().unwrap().genesis_id();
        self.queue
            .lock()
            .unwrap()
            .extend(keys.iter().take(3).enumerate().map(|(i, k)| {
                Tx::Gov(GovProposal::for_epoch(
                    id,
                    i + 1,
                    epoch,
                    format!("set_min_fee {}", epoch + 1),
                    k,
                ))
            }));
    }

    async fn wait(&self, height: u64) {
        timeout(Duration::from_secs(30), async {
            while self.ledger.read().unwrap().current_round < height {
                assert!(!self.task.is_finished());
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("certified block timeout");
    }

    async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn partition_requires_three_of_four_and_offline_validator_replays_history() {
    let keys: Vec<_> = (0..4).map(|_| BlsKeypair::generate().unwrap()).collect();
    let mut cfg = Config::default();
    cfg.initial_balances.truncate(1);
    cfg.initial_balances
        .extend(keys.iter().map(|k| (hex::encode(k.public_bytes()), 100)));
    cfg.initial_stakes = (1..=4).map(|i| (i, 10)).collect();
    cfg.validator_vrf_keys = keys
        .iter()
        .map(|k| hex::encode(&VrfKeypair::for_validator(k).unwrap().pk))
        .collect();
    cfg.vrf_win_limit = 100;
    let dir = tempfile::tempdir().unwrap();
    let open = |i: usize| Storage::open(dir.path().join(i.to_string())).unwrap();
    let a = Peer::start(0, &cfg, &keys, open(0), &[]).await;
    let b = Peer::start(1, &cfg, &keys, open(1), &[a.addr.clone()]).await;
    let c = Peer::start(2, &cfg, &keys, open(2), &[]).await;
    let d = Peer::start(3, &cfg, &keys, open(3), &[c.addr.clone()]).await;
    for peer in [&a, &b, &c, &d] {
        peer.enqueue(&keys, 0);
    }
    sleep(Duration::from_secs(5)).await;
    for peer in [&a, &b, &c, &d] {
        assert!(!peer.task.is_finished());
        assert_eq!(peer.ledger.read().unwrap().current_round, 0);
    }
    c.stop().await;
    d.stop().await;
    let c = Peer::start(2, &cfg, &keys, open(2), &[a.addr.clone(), b.addr.clone()]).await;
    c.enqueue(&keys, 0);
    for peer in [&a, &b, &c] {
        peer.wait(1).await;
    }
    for peer in [&a, &b, &c] {
        peer.enqueue(&keys, 1);
    }
    for peer in [&a, &b, &c] {
        peer.wait(2).await;
    }
    // Restart the serving node so the two missing blocks must come from disk.
    c.stop().await;
    let snapshot = open(2).export_checkpoint(&cfg).unwrap();
    use sha2::{Digest, Sha256};
    let pin = hex::encode(Sha256::digest(&snapshot));
    let restored = open(4);
    assert!(restored.import_checkpoint(&cfg, &snapshot, "bad").is_err());
    let mut other = cfg.clone();
    other.chain_name.push('x');
    assert!(restored.import_checkpoint(&other, &snapshot, &pin).is_err());
    assert_eq!(
        restored.import_checkpoint(&cfg, &snapshot, &pin).unwrap(),
        2
    );
    assert!(restored.import_checkpoint(&cfg, &snapshot, &pin).is_err());
    assert!(restored.certified_block(1).unwrap().is_none());
    let loaded = Ledger::new_with_store(vec![], Some(&restored), &cfg).unwrap();
    assert_eq!(loaded.chain.tip, a.ledger.read().unwrap().chain.tip);
    assert_eq!(loaded.commitment, a.ledger.read().unwrap().commitment);
    let c = Peer::start(2, &cfg, &keys, open(2), &[]).await;
    // No explicit dial here. The reconnect timer must discover the boot peer.
    let mut recovering = cfg.clone();
    recovering.boot_nodes = vec![c.addr.to_string()];
    let d = Peer::start(3, &recovering, &keys, open(3), &[]).await;
    d.wait(2).await;
    let root = a.ledger.read().unwrap().commitment;
    let tip = a.ledger.read().unwrap().chain.tip;
    for peer in [&a, &b, &c, &d] {
        let l = peer.ledger.read().unwrap();
        assert_eq!(l.chain.tip, tip);
        assert_eq!(l.current_round, 2);
        assert_eq!(l.config.min_fee, 2);
        assert_eq!(l.commitment, root);
    }
    for peer in [a, b, c, d] {
        peer.stop().await;
    }
}
