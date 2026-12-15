use futures::prelude::*;
use libp2p::{
    core::upgrade,
    gossipsub::{
        self, Behaviour as Gossipsub, Event as GossipsubEvent, IdentTopic as Topic, Message,
        MessageAuthenticity, MessageId,
    },
    identity,
    kad::{store::MemoryStore, Behaviour as Kademlia, Event as KademliaEvent},
    mdns::{tokio::Behaviour as Mdns, Config as MdnsConfig},
    multiaddr::Multiaddr,
    noise,
    request_response::{self, Codec, Config as RequestResponseConfig, ProtocolSupport},
    swarm::{NetworkBehaviour, SwarmEvent},
    tcp, yamux, PeerId, Swarm, SwarmBuilder, Transport,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub const PROTOCOL_VERSION: u8 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum P2PMessage {
    NewTx(Vec<u8>),    // 新交易（可用bincode序列化的Tx结构体）
    NewBlock(Vec<u8>), // 新区块头/区块体
    VrfProof(Vec<u8>), // 出块VRF证明
    AggSig(Vec<u8>),   // 聚合BLS签名
    Ping,
    Pong,
    Sync(u64),
    Consensus(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct ChainProtocol;
impl AsRef<str> for ChainProtocol {
    fn as_ref(&self) -> &str {
        "/yourcoin/chain/3.0"
    }
}

// Codec: bincode序列化P2P消息
#[derive(Clone, Default)]
pub struct ChainCodec;
const MAX_MSG_LEN: usize = 1024 * 1024; // 1 MiB

/// Parameters for configuring gossipsub when constructing [`P2PNode`].
#[derive(Clone, Copy)]
pub struct GossipParams {
    /// Interval for gossipsub heartbeat.
    pub heartbeat: Duration,
    /// Target mesh size.
    pub mesh_n: usize,
    /// Minimum mesh size.
    pub mesh_n_low: usize,
    /// Maximum mesh size.
    pub mesh_n_high: usize,
    /// Maximum number of peer addresses to keep
    pub max_known_addrs: usize,
}

impl Default for GossipParams {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(1),
            mesh_n: 64,
            mesh_n_low: 32,
            mesh_n_high: 96,
            max_known_addrs: 10_000,
        }
    }
}
#[async_trait::async_trait]
impl Codec for ChainCodec {
    type Protocol = ChainProtocol;
    type Request = P2PMessage;
    type Response = P2PMessage;

    async fn read_request<T>(&mut self, _: &ChainProtocol, io: &mut T) -> io::Result<Self::Request>
    where
        T: AsyncRead + Unpin + Send,
    {
        let mut version = [0u8; 1];
        io.read_exact(&mut version).await?;
        if version[0] != PROTOCOL_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "version mismatch",
            ));
        }
        let mut len_buf = [0u8; 4];
        io.read_exact(&mut len_buf).await?;
        let len = u32::from_be_bytes(len_buf) as usize;
        if len > MAX_MSG_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "message too large",
            ));
        }
        let mut buf = vec![0u8; len];
        io.take(len as u64).read_exact(&mut buf).await?;
        let msg: P2PMessage = bincode::deserialize(&buf).map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(msg)
    }

    async fn read_response<T>(
        &mut self,
        _: &ChainProtocol,
        io: &mut T,
    ) -> io::Result<Self::Response>
    where
        T: AsyncRead + Unpin + Send,
    {
        self.read_request(&ChainProtocol, io).await
    }

    async fn write_request<T>(
        &mut self,
        _: &ChainProtocol,
        io: &mut T,
        req: Self::Request,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        let ser = bincode::serialize(&req)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "serialize"))?;
        if ser.len() > MAX_MSG_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "message too large",
            ));
        }
        let mut buf = vec![PROTOCOL_VERSION];
        buf.extend_from_slice(&(ser.len() as u32).to_be_bytes());
        buf.extend_from_slice(&ser);
        io.write_all(&buf).await
    }

    async fn write_response<T>(
        &mut self,
        _: &ChainProtocol,
        io: &mut T,
        resp: Self::Response,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        self.write_request(&ChainProtocol, io, resp).await
    }
}

#[derive(NetworkBehaviour)]
#[behaviour(out_event = "P2PEvent")]
pub struct P2PBehaviour {
    pub request_response: request_response::Behaviour<ChainCodec>,
    pub gossipsub: Gossipsub,
    pub kademlia: Kademlia<MemoryStore>,
}

#[derive(Debug)]
pub enum P2PEvent {
    RequestResponse(request_response::Event<P2PMessage, P2PMessage>),
    Gossip(GossipsubEvent),
    Kad(KademliaEvent),
}

impl From<request_response::Event<P2PMessage, P2PMessage>> for P2PEvent {
    fn from(event: request_response::Event<P2PMessage, P2PMessage>) -> Self {
        P2PEvent::RequestResponse(event)
    }
}

impl From<GossipsubEvent> for P2PEvent {
    fn from(event: GossipsubEvent) -> Self {
        P2PEvent::Gossip(event)
    }
}

impl From<KademliaEvent> for P2PEvent {
    fn from(event: KademliaEvent) -> Self {
        P2PEvent::Kad(event)
    }
}

pub struct P2PNode {
    pub peer_id: PeerId,
    pub swarm: Swarm<P2PBehaviour>,
    pub connected_peers: HashSet<PeerId>,
    pub topic: Topic,
    #[allow(dead_code)]
    mdns: Option<Mdns>,
    known_addrs: Vec<Multiaddr>,
    outbound: HashMap<PeerId, Multiaddr>,
    msg_stats: HashMap<PeerId, (u32, Instant)>,
    pending_reconnects: Vec<(Multiaddr, Instant)>,
    reconnect_interval: Duration,
    max_known_addrs: usize,
}

impl P2PNode {
    /// 创建并启动P2P节点（端口：0=随机/动态，mdns本地发现，支持手动dial）
    pub async fn new(
        listen_addr: Multiaddr,
        use_mdns: bool,
        gossip: GossipParams,
    ) -> io::Result<Self> {
        // Load or generate persistent key
        let key_path = "p2p.key";
        let id_keys = match std::fs::read(key_path) {
            Ok(bytes) => identity::Keypair::from_protobuf_encoding(&bytes)
                .map_err(|e| io::Error::other(format!("decode key: {e:?}")))?,
            Err(_) => {
                let k = identity::Keypair::generate_ed25519();
                if let Ok(bytes) = k.to_protobuf_encoding() {
                    let _ = std::fs::write(key_path, &bytes);
                }
                k
            }
        };
        Self::with_identity(listen_addr, use_mdns, gossip, id_keys)
    }

    /// Create an independent peer without reading or persisting a node key.
    pub fn ephemeral(listen_addr: Multiaddr, gossip: GossipParams) -> io::Result<Self> {
        Self::with_identity(
            listen_addr,
            false,
            gossip,
            identity::Keypair::generate_ed25519(),
        )
    }

    fn with_identity(
        listen_addr: Multiaddr,
        use_mdns: bool,
        gossip: GossipParams,
        id_keys: identity::Keypair,
    ) -> io::Result<Self> {
        let peer_id = PeerId::from(id_keys.public());
        println!("[P2P] PeerId: {}", peer_id);

        // 加密传输
        let noise_config = noise::Config::new(&id_keys)
            .map_err(|e| io::Error::other(format!("noise config: {e:?}")))?;

        // Transport
        let transport = tcp::tokio::Transport::new(tcp::Config::default().nodelay(true))
            .upgrade(upgrade::Version::V1)
            .authenticate(noise_config)
            .multiplex(yamux::Config::default())
            .boxed();

        // RequestResponse协议
        let req_proto = ChainProtocol;
        let protocols = std::iter::once((req_proto.clone(), ProtocolSupport::Full));
        let cfg = RequestResponseConfig::default().with_request_timeout(Duration::from_secs(5));
        let req_res = request_response::Behaviour::<ChainCodec>::new(protocols, cfg);

        // Optional mDNS discovery
        let mdns = if use_mdns {
            Some(Mdns::new(MdnsConfig::default(), peer_id)?)
        } else {
            None
        };

        // gossipsub for broadcast
        let gossipsub_config = gossipsub::ConfigBuilder::default()
            .max_transmit_size(MAX_MSG_LEN)
            .heartbeat_interval(gossip.heartbeat)
            .mesh_n(gossip.mesh_n)
            .mesh_n_low(gossip.mesh_n_low)
            .mesh_n_high(gossip.mesh_n_high)
            .message_id_fn(|m: &Message| {
                let hash = Sha256::digest(&m.data);
                MessageId::from(hash.as_slice())
            })
            .build()
            .map_err(|e| io::Error::other(format!("gossipsub config: {e:?}")))?;
        let mut gossipsub = Gossipsub::new(
            MessageAuthenticity::Signed(id_keys.clone()),
            gossipsub_config,
        )
        .map_err(|e| io::Error::other(format!("gossipsub init: {e:?}")))?;
        let topic = Topic::new("yourcoin-msg-v3");
        gossipsub
            .subscribe(&topic)
            .map_err(|e| io::Error::other(format!("gossipsub subscribe: {e:?}")))?;

        // Kademlia DHT for peer discovery
        let store = MemoryStore::new(peer_id);
        let kademlia = Kademlia::new(peer_id, store);

        // 组合行为
        let behaviour = P2PBehaviour {
            request_response: req_res,
            gossipsub,
            kademlia,
        };

        // Swarm
        let mut swarm = SwarmBuilder::with_existing_identity(id_keys.clone())
            .with_tokio()
            .with_other_transport(|_| transport)
            .map_err(|e| io::Error::other(format!("transport: {e:?}")))?
            .with_behaviour(|_| behaviour)
            .map_err(|e| io::Error::other(format!("behaviour: {e:?}")))?
            .with_swarm_config(|cfg| cfg.with_idle_connection_timeout(Duration::from_secs(60)))
            .build();
        swarm
            .listen_on(listen_addr.clone())
            .map_err(io::Error::other)?;

        Ok(P2PNode {
            peer_id,
            swarm,
            connected_peers: HashSet::new(),
            topic,
            mdns,
            known_addrs: vec![],
            outbound: HashMap::new(),
            msg_stats: HashMap::new(),
            pending_reconnects: Vec::new(),
            reconnect_interval: Duration::from_secs(5),
            max_known_addrs: gossip.max_known_addrs,
        })
    }

    /// 广播消息给所有节点 via gossipsub
    pub fn broadcast(&mut self, msg: P2PMessage) {
        let data = match bincode::serialize(&msg) {
            Ok(d) => d,
            Err(e) => {
                log::error!("bincode serialize failed: {e}");
                return;
            }
        };
        if let Err(e) = self
            .swarm
            .behaviour_mut()
            .gossipsub
            .publish(self.topic.clone(), data)
        {
            log::error!("gossipsub publish failed: {e}");
        }
    }

    /// 直接向已连接节点发送request-response消息
    pub fn broadcast_direct(&mut self, msg: P2PMessage) {
        let peers: Vec<_> = self.connected_peers.iter().cloned().collect();
        for peer in peers {
            self.swarm
                .behaviour_mut()
                .request_response
                .send_request(&peer, msg.clone());
        }
    }

    pub(crate) fn note_connected(&mut self, peer: PeerId, endpoint: &libp2p::core::ConnectedPoint) {
        if let libp2p::core::ConnectedPoint::Dialer { address, .. } = endpoint {
            self.outbound.insert(peer, address.clone());
        }
    }

    pub(crate) fn note_disconnected(&mut self, peer: PeerId) {
        self.outbound.remove(&peer);
    }

    pub(crate) fn retry_disconnected(&mut self, boot: &[String]) {
        let mut addresses = self.known_addrs.clone();
        for addr in boot.iter().filter_map(|s| s.parse::<Multiaddr>().ok()) {
            if !addresses.contains(&addr) {
                addresses.push(addr);
            }
        }
        for addr in addresses {
            if !self.outbound.values().any(|remote| {
                remote.as_ref().starts_with(addr.as_ref())
                    || addr.as_ref().starts_with(remote.as_ref())
            }) {
                let _ = self.swarm.dial(addr);
            }
        }
    }

    fn add_known_addr(&mut self, addr: Multiaddr) {
        if self.known_addrs.contains(&addr) {
            return;
        }
        self.known_addrs.push(addr);
        if self.known_addrs.len() > self.max_known_addrs {
            self.known_addrs.remove(0);
        }
    }

    /// 手动dial新的节点
    pub fn dial(&mut self, addr: Multiaddr) -> io::Result<()> {
        self.swarm.dial(addr.clone()).map_err(io::Error::other)?;
        self.add_known_addr(addr);
        Ok(())
    }

    /// 事件主循环（应在tokio任务里运行）
    pub async fn run_loop<F>(
        &mut self,
        mut on_msg: F,
        mut cmd_rx: Option<mpsc::UnboundedReceiver<P2PMessage>>,
    ) where
        F: FnMut(P2PMessage, PeerId) + Send + 'static,
    {
        loop {
            // reconnect if needed
            let now = Instant::now();
            let mut i = 0;
            while i < self.pending_reconnects.len() {
                if now >= self.pending_reconnects[i].1 {
                    let addr = self.pending_reconnects.remove(i).0.clone();
                    let _ = self.swarm.dial(addr.clone());
                    self.add_known_addr(addr);
                } else {
                    i += 1;
                }
            }

            tokio::select! {
                cmd = async { cmd_rx.as_mut().unwrap().recv().await }, if cmd_rx.is_some() => {
                    match cmd {
                        Some(m) => self.broadcast(m),
                        None => cmd_rx = None,
                    }
                },
                event = self.swarm.next() => {
                    if let Some(ev) = event {
                        match ev {
                            SwarmEvent::Behaviour(P2PEvent::RequestResponse(request_response::Event::Message { peer, message })) => {
                                let allowed = {
                                    let entry = self.msg_stats.entry(peer).or_insert((0u32, Instant::now()));
                                    if entry.1.elapsed() > Duration::from_secs(1) { *entry = (0, Instant::now()); }
                                    entry.0 += 1;
                                    if entry.0 > 50 {
                                        println!("[P2P] peer {:?} rate limit exceeded", peer);
                                        self.swarm.disconnect_peer_id(peer).ok();
                                        false
                                    } else { true }
                                };
                                if allowed {
                                    match message {
                                        request_response::Message::Request { request, channel, .. } => {
                                            on_msg(request.clone(), peer);
                                            self.swarm.behaviour_mut().request_response.send_response(channel, P2PMessage::Pong).ok();
                                        }
                                        request_response::Message::Response { response, .. } => {
                                            on_msg(response.clone(), peer);
                                        }
                                    }
                                }
                            }
                            SwarmEvent::Behaviour(P2PEvent::Gossip(GossipsubEvent::Message { message, .. })) => {
                                    if let Ok(msg) = bincode::deserialize::<P2PMessage>(&message.data) {
                                        on_msg(msg, message.source.unwrap_or_else(PeerId::random));
                                    }
                            }
                            SwarmEvent::Behaviour(P2PEvent::Kad(_)) => {}
                            SwarmEvent::ConnectionEstablished { peer_id, .. } => {
                                println!("[P2P] 连接新节点: {:?}", peer_id);
                                self.connected_peers.insert(peer_id);
                            }
                            SwarmEvent::ConnectionClosed { peer_id, num_established: 0, .. } => {
                                println!("[P2P] 断开节点: {:?}", peer_id);
                                self.connected_peers.remove(&peer_id);
                                if let Some(addr) = self.known_addrs.last().cloned() {
                                    self.pending_reconnects.push((addr, Instant::now() + self.reconnect_interval));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
}
