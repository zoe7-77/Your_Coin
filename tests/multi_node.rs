use futures::StreamExt;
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
            if matches!(msg, P2PMessage::Ping) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        },
        Some(rx),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn test_multi_node_ping() {
    let base = 32000u16;
    let addr0: Multiaddr = format!("/ip4/127.0.0.1/tcp/{}", base).parse().unwrap();
    let addr1: Multiaddr = format!("/ip4/127.0.0.1/tcp/{}", base + 1).parse().unwrap();
    let addr2: Multiaddr = format!("/ip4/127.0.0.1/tcp/{}", base + 2).parse().unwrap();

    let params = GossipParams::default();
    let mut n0 = P2PNode::ephemeral(addr0.clone(), params).unwrap();
    let mut n1 = P2PNode::ephemeral(addr1.clone(), params).unwrap();
    let mut n2 = P2PNode::ephemeral(addr2.clone(), params).unwrap();

    n0.dial(addr1.clone()).unwrap();
    n0.dial(addr2.clone()).unwrap();
    // Poll all swarms until the publisher has both subscriptions. Two simultaneous
    // dials for one pair can close the redundant connection during publication.
    tokio::time::timeout(Duration::from_secs(8), async {
        while n0
            .swarm
            .behaviour()
            .gossipsub
            .all_peers()
            .filter(|(_, topics)| topics.contains(&&n0.topic.hash()))
            .count()
            < 2
        {
            tokio::select! {
                _ = n0.swarm.next() => {},
                _ = n1.swarm.next() => {},
                _ = n2.swarm.next() => {},
            }
        }
    })
    .await
    .expect("two subscribers");

    let (tx0, rx0) = mpsc::unbounded_channel();
    let (tx1, rx1) = mpsc::unbounded_channel();
    let (tx2, rx2) = mpsc::unbounded_channel();
    let counter = Arc::new(AtomicUsize::new(0));

    let c1 = counter.clone();
    let h0 = tokio::spawn(run_node(n0, rx0, counter.clone()));
    let h1 = tokio::spawn(run_node(n1, rx1, c1.clone()));
    let h2 = tokio::spawn(run_node(n2, rx2, c1));

    tx0.send(P2PMessage::Ping).unwrap();
    sleep(Duration::from_secs(2)).await;

    assert!(counter.load(Ordering::SeqCst) >= 2);

    drop(tx0);
    drop(tx1);
    drop(tx2);
    h0.abort();
    h1.abort();
    h2.abort();
}
