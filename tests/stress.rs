use libp2p::multiaddr::Multiaddr;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::sync::mpsc;
use tokio::time::{sleep, Duration};
use your_coin::p2p::{GossipParams, P2PMessage, P2PNode};

async fn run_node(
    mut node: P2PNode,
    rx: mpsc::UnboundedReceiver<P2PMessage>,
    counter: Arc<AtomicUsize>,
) {
    node.run_loop(
        move |msg, _| {
            if matches!(msg, P2PMessage::NewTx(_)) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        },
        Some(rx),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn stress_gossip() {
    let base = 33000u16;
    let mut handles = Vec::new();
    let mut senders = Vec::new();
    let counter = Arc::new(AtomicUsize::new(0));
    let params = GossipParams::default();
    for i in 0..3 {
        let addr: Multiaddr = format!("/ip4/127.0.0.1/tcp/{}", base + i).parse().unwrap();
        let mut node = P2PNode::ephemeral(addr.clone(), params).unwrap();
        for j in 0..i {
            let d: Multiaddr = format!("/ip4/127.0.0.1/tcp/{}", base + j).parse().unwrap();
            node.dial(d).unwrap();
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let c = counter.clone();
        let h = tokio::spawn(run_node(node, rx, c));
        handles.push(h);
        senders.push(tx);
    }
    sleep(Duration::from_secs(1)).await;
    // Gossipsub deduplicates by payload hash. Send 60 distinct messages.
    for sequence in 0..20 {
        for (sender, tx) in senders.iter().enumerate() {
            tx.send(P2PMessage::NewTx(vec![sender as u8, sequence]))
                .unwrap();
        }
    }
    sleep(Duration::from_secs(3)).await;
    assert!(counter.load(Ordering::SeqCst) >= 40);
    for tx in senders {
        drop(tx);
    }
    for h in handles {
        h.abort();
    }
}
