use super::*;
use crate::{bls::BlsAggSignature, Storage};
use bincode::Options;
use libp2p::request_response;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokio::time::Instant;

fn encode(value: &impl serde::Serialize) -> Result<Vec<u8>> {
    bincode::serialize(value).map_err(|e| YourCoinError::SerializeError(e.to_string()))
}

fn parent_id(ledger: &Ledger) -> Result<[u8; 32]> {
    use std::sync::atomic::Ordering;
    let nonces: Vec<_> = ledger
        .nonces
        .iter()
        .map(|n| n.load(Ordering::SeqCst))
        .collect();
    crate::utils::blake2b32(&encode(&(
        (
            &ledger.config.chain_name,
            ledger.config.genesis_time,
            &ledger.config.validator_vrf_keys,
        ),
        (
            &ledger.chain,
            &ledger.last_active,
            &ledger.recycled,
            ledger.last_checked,
        ),
        (&ledger.genesis_id, &ledger.owners),
        &ledger.config.initial_stakes,
        &ledger.config.kzg_params_hash,
        ledger.config.block_time_secs,
        ledger.config.max_block_size,
        ledger.config.min_fee,
        ledger.config.vrf_threshold,
        ledger.config.vrf_win_limit,
        &ledger.balances,
        &ledger.stakes,
        nonces,
        &ledger.governance,
        ledger.current_round,
    ))?)
}

type Id = [u8; 32];
type Signatures = BTreeMap<usize, Vec<u8>>;
use crate::validators::{vote_bytes, Evidence, COMMIT, PREPARE};
const ORIGIN: &[u8] = b"YourCoin/proposer/v5";
const MAX_BODY: usize = 768 * 1024;

fn invalid() -> YourCoinError {
    YourCoinError::InvalidBlock("invalid proposal or certificate".into())
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(1024 * 1024)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|_| invalid())
}

#[derive(Clone, Serialize, Deserialize)]
struct Block {
    chain: Id,
    height: u64,
    parent: Id,
    // Unix timestamp at the start of the original proposal slot.
    slot: u64,
    proof: Vec<u8>,
    txs: Vec<Tx>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Proposal {
    block: Block,
    origin: Vec<u8>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Certificate {
    proposal: Proposal,
    view: u64,
    // One bit per committee position, bounded by Config::validate (256).
    signers: [u8; 32],
    signature: Vec<u8>,
}

#[derive(Clone, Serialize, Deserialize)]
enum Wire {
    Proposal(Proposal),
    Vote {
        view: u64,
        id: Id,
        commit: bool,
        index: usize,
        sig: Vec<u8>,
    },
    Prepared(Certificate),
    Final(Certificate),
}

fn sign(key: &BlsKeypair, data: &[u8], domain: &[u8]) -> Vec<u8> {
    BlsSignature::sign(&key.secret, data, domain)
        .to_bytes()
        .to_vec()
}

fn valid(pk: &PublicKey, bytes: &[u8], data: &[u8], domain: &[u8]) -> bool {
    BlsSignature::from_bytes(bytes).is_some_and(|sig| sig.verify(pk, data, domain))
}

fn quorum(n: usize) -> usize {
    n * 2 / 3 + 1
}

impl Block {
    fn id(&self) -> Result<Id> {
        crate::utils::blake2b32(&encode(self)?)
    }
}

// Only the certified parent determines voter positions.
struct Committee {
    keys: Vec<PublicKey>,
    accounts: Vec<usize>,
    vrfs: Vec<Vec<u8>>,
}
impl Committee {
    fn new(l: &Ledger, genesis: &[PublicKey]) -> Result<Self> {
        l.config.validate()?;
        if genesis.len() != l.config.initial_stakes.len()
            || genesis
                .iter()
                .zip(&l.config.initial_stakes)
                .any(|(k, (i, _))| l.account_pubkey_bytes(*i).as_deref() != Some(&k.to_bytes()))
        {
            return Err(invalid());
        }
        let r = &l.chain.registry;
        let accounts = r.committee.clone();
        if accounts.is_empty()
            || accounts.len() > 256
            || accounts
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != accounts.len()
        {
            return Err(invalid());
        }
        let mut keys = vec![];
        let mut vrfs = vec![];
        for &i in &accounts {
            keys.push(
                PublicKey::key_validate(&l.account_pubkey_bytes(i).ok_or_else(invalid)?)
                    .map_err(|_| invalid())?,
            );
            vrfs.push(r.keys.get(&i).ok_or_else(invalid)?.clone());
        }
        Ok(Self {
            accounts,
            keys,
            vrfs,
        })
    }
    fn leader(&self, l: &Ledger, slot: u64) -> usize {
        ((slot / l.config.block_time_secs) % self.keys.len() as u64) as usize
    }

    fn stage(&self, l: &Ledger, p: &Proposal, now: u64) -> Result<Ledger> {
        let b = &p.block;
        let period = l.config.block_time_secs;
        if b.chain != l.genesis_id()
            || b.height != l.current_round.checked_add(1).ok_or_else(invalid)?
            || b.slot <= l.chain.slot
            || b.slot > now
            || b.slot % period != 0
            || b.parent != parent_id(l)?
            || b.txs.is_empty()
            || encode(&b.txs)?.len() > l.config.max_block_size.min(MAX_BODY)
        {
            return Err(invalid());
        }
        let i = self.leader(l, b.slot);
        let account = self.accounts[i];
        let id = b.id()?;
        if !valid(&self.keys[i], &p.origin, &id, ORIGIN) {
            return Err(invalid());
        }
        let output = crate::vrf::verify_with_context(&self.vrfs[i], b.slot, &b.parent, &b.proof)?;
        if !check_lottery(&output, calc_threshold(l.config.vrf_threshold)) {
            return Err(invalid());
        }
        let mut next = l.clone();
        if l.chain.slot / period / 100 != b.slot / period / 100 {
            next.chain.wins.clear();
        }
        let wins = next.chain.wins.entry(account).or_default();
        if *wins >= l.config.vrf_win_limit {
            return Err(invalid());
        }
        *wins += 1;
        next.set_current_round(b.height);
        if apply_batch(&mut next, &b.txs).len() != b.txs.len() {
            return Err(invalid());
        }
        if next.balances[0] >= BLOCK_REWARD {
            next.transfer_from_genesis(account, BLOCK_REWARD)?;
        }
        next.chain.registry.advance(b.height, &output)?;
        next.chain.tip = id;
        next.chain.slot = b.slot;
        Ok(next)
    }

    fn verify(&self, l: &Ledger, c: &Certificate, now: u64, domain: &[u8]) -> Result<Ledger> {
        if c.view < c.proposal.block.slot
            || c.view > now
            || c.view % l.config.block_time_secs != 0
            || c.signature.len() != crate::bls::SIGNATURE_LEN
        {
            return Err(invalid());
        }
        let mut voters = Vec::new();
        for (byte, mask) in c.signers.iter().enumerate() {
            for bit in 0..8 {
                if mask & (1 << bit) != 0 {
                    voters.push(self.keys.get(byte * 8 + bit).ok_or_else(invalid)?);
                }
            }
        }
        if voters.len() < quorum(self.keys.len()) {
            return Err(invalid());
        }
        let id = c.proposal.block.id()?;
        let messages: Vec<_> = voters
            .iter()
            .map(|pk| vote_bytes(pk, &l.genesis_id(), c.proposal.block.height, c.view, &id))
            .collect();
        let refs: Vec<_> = messages.iter().map(Vec::as_slice).collect();
        let signature = blst::min_pk::Signature::from_bytes(&c.signature).map_err(|_| invalid())?;
        if signature.aggregate_verify(true, &refs, domain, &voters, true)
            != blst::BLST_ERROR::BLST_SUCCESS
        {
            return Err(invalid());
        }
        self.stage(l, &c.proposal, now)
    }
}

/// Flush intent before releasing a signature. A prepare quorum locks a value.
/// Later slots can carry that exact value forward or justify a change with a
/// newer prepare quorum. Neither a timeout nor a peer's height clears a lock.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Safety {
    parent: Id,
    prepared: Option<(u64, Id)>,
    locked: Option<Certificate>,
}

impl Safety {
    fn prepare(&mut self, view: u64, id: Id) -> Result<()> {
        if let Some((v, old)) = self.prepared {
            if v > view || (v == view && old != id) {
                return Err(invalid());
            }
        }
        if let Some(c) = &self.locked {
            if c.view > view || c.proposal.block.id()? != id {
                return Err(invalid());
            }
        }
        self.prepared = Some((view, id));
        Ok(())
    }

    fn lock(&mut self, c: Certificate) -> Result<()> {
        if let Some(old) = &self.locked {
            if c.view < old.view
                || (c.view == old.view && c.proposal.block.id()? != old.proposal.block.id()?)
            {
                return Err(invalid());
            }
        }
        self.locked = Some(c);
        Ok(())
    }

    fn can_commit(&self, view: u64, id: Id) -> bool {
        self.locked
            .as_ref()
            .is_some_and(|c| c.view == view && c.proposal.block.id().ok() == Some(id))
            && self.prepared.is_none_or(|(v, _)| v <= view)
    }

    fn flush(&self, db: Option<&Storage>) -> Result<()> {
        if let Some(db) = db {
            db.save_vote_state(&encode(self)?)?;
        }
        Ok(())
    }
}

struct Ballot {
    proposal: Proposal,
    id: Id,
    prepare: Signatures,
    commit: Signatures,
}

impl Ballot {
    fn new(proposal: Proposal) -> Result<Self> {
        Ok(Self {
            id: proposal.block.id()?,
            proposal,
            prepare: BTreeMap::new(),
            commit: BTreeMap::new(),
        })
    }
    fn certificate(&self, view: u64, commit: bool) -> Result<Certificate> {
        let votes = if commit { &self.commit } else { &self.prepare };
        let mut signers = [0u8; 32];
        let mut signatures = Vec::with_capacity(votes.len());
        for (&idx, bytes) in votes {
            *signers.get_mut(idx / 8).ok_or_else(invalid)? |= 1 << (idx % 8);
            signatures.push(BlsSignature::from_bytes(bytes).ok_or_else(invalid)?);
        }
        let signature = BlsAggSignature::aggregate(&signatures)
            .ok_or_else(invalid)?
            .to_bytes()
            .to_vec();
        Ok(Certificate {
            proposal: self.proposal.clone(),
            view,
            signers,
            signature,
        })
    }
    fn add(&mut self, keys: &[PublicKey], view: u64, index: usize, commit: bool, sig: Vec<u8>) {
        let (votes, domain) = if commit {
            (&mut self.commit, COMMIT)
        } else {
            (&mut self.prepare, PREPARE)
        };
        if !votes.contains_key(&index)
            && keys.get(index).is_some_and(|k| {
                valid(
                    k,
                    &sig,
                    &vote_bytes(
                        k,
                        &self.proposal.block.chain,
                        self.proposal.block.height,
                        view,
                        &self.id,
                    ),
                    domain,
                )
            })
        {
            votes.insert(index, sig);
        }
    }
}

fn wire(msg: &Wire) -> Result<P2PMessage> {
    Ok(P2PMessage::Consensus(encode(msg)?))
}

fn broadcast_vote(
    node: &mut P2PNode,
    ballot: &mut Ballot,
    key: &BlsKeypair,
    index: usize,
    view: u64,
    commit: bool,
) -> Result<()> {
    let id = ballot.id;
    let sig = sign(
        key,
        &vote_bytes(
            &key.public,
            &ballot.proposal.block.chain,
            ballot.proposal.block.height,
            view,
            &id,
        ),
        if commit { COMMIT } else { PREPARE },
    );
    let votes = if commit {
        &mut ballot.commit
    } else {
        &mut ballot.prepare
    };
    votes.insert(index, sig.clone());
    node.broadcast(wire(&Wire::Vote {
        view,
        id,
        commit,
        index,
        sig,
    })?);
    Ok(())
}

fn make_proposal(
    l: &Ledger,
    queue: &Mutex<VecDeque<Tx>>,
    slot: u64,
    key: &BlsKeypair,
    vrf: &VrfKeypair,
) -> Result<Option<Proposal>> {
    let txs: Vec<_> = {
        let mut q = queue
            .lock()
            .map_err(|_| YourCoinError::StorageError("pool lock".into()))?;
        q.retain(|t| t.verify(l).is_ok());
        let mut available = l.config.max_block_size.min(MAX_BODY).saturating_sub(8);
        q.iter()
            .take_while(|t| {
                let Ok(size) = bincode::serialized_size(t) else {
                    return false;
                };
                let Some(rest) = available.checked_sub(size as usize) else {
                    return false;
                };
                available = rest;
                true
            })
            .cloned()
            .collect()
    };
    if txs.is_empty() {
        return Ok(None);
    }
    let height = l.current_round.checked_add(1).ok_or_else(invalid)?;
    let mut preview = l.clone();
    preview.set_current_round(height);
    let txs = apply_batch(&mut preview, &txs);
    if txs.is_empty() {
        return Ok(None);
    }
    let parent = parent_id(l)?;
    let pf = crate::vrf::prove_with_context(vrf, slot, &parent)?;
    if !check_lottery(&pf.output, calc_threshold(l.config.vrf_threshold)) {
        return Ok(None);
    }
    let block = Block {
        chain: l.genesis_id(),
        height,
        parent,
        slot,
        proof: pf.proof,
        txs,
    };
    let origin = sign(key, &block.id()?, ORIGIN);
    Ok(Some(Proposal { block, origin }))
}

fn ask(node: &mut P2PNode, peer: libp2p::PeerId, height: u64) {
    node.swarm
        .behaviour_mut()
        .request_response
        .send_request(&peer, P2PMessage::Sync(height));
}

fn read_history(
    db: Option<&Storage>,
    memory: &BTreeMap<u64, Vec<u8>>,
    height: u64,
) -> Result<Option<Vec<u8>>> {
    match db {
        Some(s) => s.certified_block(height),
        None => Ok(memory.get(&height).cloned()),
    }
}

fn poisoned<T>(_: std::sync::PoisonError<T>) -> YourCoinError {
    YourCoinError::StorageError("consensus lock poisoned".into())
}

#[allow(clippy::too_many_arguments)]
pub async fn run_persistent_committee(
    mut node: P2PNode,
    ledger: Arc<RwLock<Ledger>>,
    pool: Arc<Mutex<VecDeque<Tx>>>,
    key: BlsKeypair,
    vrf: VrfKeypair,
    account: usize,
    keys: &[PublicKey],
    metrics: Option<crate::monitor::Metrics>,
    persist: Option<CommitHook>,
    storage: Option<Storage>,
) -> Result<()> {
    let db = storage.as_ref();
    let (mut committee, parent, mut height, boot) = {
        let l = ledger.read().map_err(poisoned)?;
        (
            Committee::new(&l, keys)?,
            parent_id(&l)?,
            l.current_round,
            l.config.boot_nodes.clone(),
        )
    };
    let position = |c: &Committee| {
        c.keys
            .iter()
            .position(|k| *k == key.public)
            .filter(|&i| c.vrfs[i] == vrf.pk)
            .unwrap_or(usize::MAX)
    };
    let mut me = position(&committee);
    if committee.accounts.contains(&account)
        && (me == usize::MAX || committee.accounts[me] != account)
    {
        return Err(YourCoinError::InvalidAccount);
    }
    let mut observed = BTreeMap::<(usize, bool), (Id, Vec<u8>)>::new();
    let mut safety = Safety {
        parent,
        ..Default::default()
    };
    if let Some(store) = db {
        if height > 0 && store.certified_block(height)?.is_none() {
            return Err(YourCoinError::StorageError(
                "uncertified legacy state: start a fresh validator data directory".into(),
            ));
        }
        if let Some(bytes) = store.vote_state()? {
            safety = decode(&bytes)?;
            if safety.parent != parent {
                return Err(YourCoinError::StorageError(
                    "voting state does not match ledger".into(),
                ));
            }
        }
    }
    let mut memory = BTreeMap::new();
    let mut view = 0;
    let mut candidate: Option<Ballot> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(150));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut sync = Instant::now();
    let mut reconnect = Instant::now() + Duration::from_secs(3);
    let mut proposed = 0;
    let mut relay = 0;
    let mut relayed = std::collections::HashSet::new();
    loop {
        let mut request_next = None;
        let mut incoming = None;
        let mut timer = false;
        tokio::select! {
            _=tick.tick()=>{
                timer=true;
                if Instant::now()>=sync {
                    sync=Instant::now()+Duration::from_secs(1);
                    let peers:Vec<_>=node.swarm.connected_peers().copied().collect();
                    if !peers.is_empty() {
                        // Relay signed transactions and double vote evidence. New registrations go
                        // through the receiving validator's authenticated RPC or wallet.
                        let pending:Vec<_>=pool.lock().map_err(poisoned)?.iter()
                            .filter(|t|!matches!(t,Tx::Register(_)) && !relayed.contains(t.signature()))
                            .take(32).cloned().collect();
                        for tx in pending {
                            node.broadcast(P2PMessage::NewTx(encode(&tx)?));
                            relayed.insert(tx.signature().to_vec());
                        }
                    }
                    for peer in peers {ask(&mut node,peer,height.saturating_add(1));}
                }
                if Instant::now()>=reconnect {
                    reconnect=Instant::now()+Duration::from_secs(5);
                    node.retry_disconnected(&boot);
                }
            }
            event=node.swarm.next()=>{
                match event {
                    Some(SwarmEvent::ConnectionEstablished{peer_id,endpoint,..})=>{
                        node.note_connected(peer_id,&endpoint);
                        ask(&mut node,peer_id,height.saturating_add(1));
                        continue;
                    }
                    Some(SwarmEvent::ConnectionClosed{peer_id,num_established:0,..})=>{
                        node.note_disconnected(peer_id);
                        continue;
                    }
                    Some(SwarmEvent::Behaviour(P2PEvent::RequestResponse(request_response::Event::Message{peer,message,..})))=>{
                        match message {
                            request_response::Message::Request{request,channel,..}=>{
                                let response=match request {
                                    P2PMessage::Sync(h) if h>0 && h<=height =>read_history(db,&memory,h)?
                                        .map(P2PMessage::Consensus).unwrap_or(P2PMessage::Pong),
                                    P2PMessage::Sync(h) if h==height.saturating_add(1)=>{
                                        match &safety.locked {
                                            Some(c)=>wire(&Wire::Prepared(c.clone()))?,
                                            None=>P2PMessage::Pong
                                        }
                                    }
                                    _=>P2PMessage::Pong,
                                };
                                let _=node.swarm.behaviour_mut().request_response.send_response(channel,response);
                                continue;
                            }
                            request_response::Message::Response{response:P2PMessage::Consensus(bytes),..}=>{
                                incoming=decode::<Wire>(&bytes).ok();
                                if matches!(incoming,Some(Wire::Final(_))) {request_next=Some(peer);}
                            }
                            _=>continue,
                        }
                    }
                    Some(SwarmEvent::Behaviour(P2PEvent::Gossip(libp2p::gossipsub::Event::Message{message,..})))=>{
                        match decode(&message.data) {
                            Ok(P2PMessage::Consensus(bytes))=>incoming=decode::<Wire>(&bytes).ok(),
                            Ok(P2PMessage::NewTx(bytes)) if bytes.len()<=65536=>{
                                let Ok(tx @ (Tx::Transfer(_)|Tx::Gov(_)|Tx::Validator(_)|Tx::Evidence(_)))=decode::<Tx>(&bytes) else {continue};
                                let l=ledger.read().map_err(poisoned)?;
                                if bytes.len()+8<=l.config.max_block_size && !relayed.contains(tx.signature()) && tx.verify(&l).is_ok(){
                                    let mut q=pool.lock().map_err(poisoned)?;
                                    if tx.enqueue(&mut q){relayed.insert(tx.signature().to_vec());}
                                }
                                continue;
                            }
                            _=>continue,
                        }
                    }
                    _=>continue,
                }
            }
        }
        let now = crate::utils::now_ts();
        let l = ledger.read().map_err(poisoned)?;
        let slot = now - now % l.config.block_time_secs;
        if slot != view {
            view = slot;
            observed.clear();
            candidate = None;
        }
        let mut finalized = None;
        let mut announce = false;
        match incoming {
            Some(Wire::Final(c)) => {
                finalized = Some(c);
            }
            Some(Wire::Prepared(c)) => {
                if safety.locked.as_ref().is_some_and(|old| old.view >= c.view)
                    || committee.verify(&l, &c, now, PREPARE).is_err()
                {
                    continue;
                }
                let ballot = Ballot::new(c.proposal.clone())?;
                safety.lock(c)?;
                safety.flush(db)?;
                if candidate.as_ref().is_none_or(|b| b.id != ballot.id) {
                    candidate = Some(ballot);
                }
            }
            Some(Wire::Proposal(p)) => {
                if p.block.slot != view
                    || candidate.is_some()
                    || safety.locked.is_some()
                    || committee.stage(&l, &p, now).is_err()
                {
                    continue;
                }
                candidate = Some(Ballot::new(p)?);
            }
            Some(Wire::Vote {
                view: v,
                id,
                commit,
                index,
                sig,
            }) => {
                if v != view || index >= committee.keys.len() {
                    continue;
                }
                let pk = &committee.keys[index];
                if !valid(
                    pk,
                    &sig,
                    &vote_bytes(pk, &l.genesis_id(), height + 1, v, &id),
                    if commit { COMMIT } else { PREPARE },
                ) {
                    continue;
                }
                let (first, signature) = observed
                    .entry((index, commit))
                    .or_insert_with(|| (id, sig.clone()));
                if *first != id {
                    Tx::Evidence(Evidence {
                        account: committee.accounts[index],
                        height: height + 1,
                        view: v,
                        commit,
                        ids: [*first, id],
                        signatures: [signature.clone(), sig.clone()],
                    })
                    .enqueue(&mut *pool.lock().map_err(poisoned)?);
                }
                let Some(b) = candidate.as_mut() else {
                    continue;
                };
                if v != view || id != b.id || index == me {
                    continue;
                }
                b.add(&committee.keys, v, index, commit, sig);
            }
            None if timer => {
                if let Some(c) = &safety.locked {
                    if relay != view {
                        node.broadcast(wire(&Wire::Prepared(c.clone()))?);
                        relay = view;
                    }
                    if candidate.is_none() {
                        candidate = Some(Ballot::new(c.proposal.clone())?);
                    }
                } else if candidate.is_none()
                    && proposed != view
                    && committee.leader(&l, view) == me
                    && slot > l.chain.slot
                    && !pool.lock().map_err(poisoned)?.is_empty()
                {
                    proposed = view;
                    let Some(p) = make_proposal(&l, &pool, view, &key, &vrf)? else {
                        continue;
                    };
                    if committee.stage(&l, &p, now).is_err() {
                        continue;
                    }
                    candidate = Some(Ballot::new(p)?);
                    announce = true;
                } else {
                    continue;
                }
            }
            None => continue,
        }

        if finalized.is_none() {
            let Some(b) = candidate.as_mut() else {
                continue;
            };
            if me != usize::MAX
                && !b.prepare.contains_key(&me)
                && safety.prepare(view, b.id).is_ok()
            {
                safety.flush(db)?;
                if announce {
                    node.broadcast(wire(&Wire::Proposal(b.proposal.clone()))?);
                }
                broadcast_vote(&mut node, b, &key, me, view, false)?;
            }
            if b.prepare.len() >= quorum(committee.keys.len())
                && safety.locked.as_ref().is_none_or(|c| c.view < view)
            {
                let cert = b.certificate(view, false)?;
                safety.lock(cert.clone())?;
                safety.flush(db)?;
                node.broadcast(wire(&Wire::Prepared(cert))?);
            }
            if me != usize::MAX && !b.commit.contains_key(&me) && safety.can_commit(view, b.id) {
                broadcast_vote(&mut node, b, &key, me, view, true)?;
            }
            if b.commit.len() >= quorum(committee.keys.len()) {
                finalized = Some(b.certificate(view, true)?);
            }
        }
        let Some(cert) = finalized else { continue };
        let Ok(next) = committee.verify(&l, &cert, now, COMMIT) else {
            continue;
        };
        drop(l);
        let mut live = ledger.write().map_err(poisoned)?;
        if parent_id(&live)? != cert.proposal.block.parent {
            continue;
        }
        let txs = &cert.proposal.block.txs;
        let bytes = encode(&Wire::Final(cert.clone()))?;
        if let Some(store) = db {
            store.commit(&next, txs, Some(&bytes))?;
        } else {
            memory.insert(next.current_round, bytes.clone());
        }
        if let Some(save) = &persist {
            save(&next, txs)?;
        }
        relayed.clear();
        height = next.current_round;
        safety = Safety {
            parent: parent_id(&next)?,
            ..Default::default()
        };
        committee = Committee::new(&next, keys)?;
        me = position(&committee);
        observed.clear();
        *live = next;
        pool.lock()
            .map_err(poisoned)?
            .retain_mut(|tx| tx.refresh_pending(&live).is_ok());
        drop(live);
        if let Some(m) = &metrics {
            m.blocks.inc();
            m.txs.inc_by(txs.len() as u64);
        }
        log::info!("certified height {height}");
        candidate = None;
        if let Some(peer) = request_next.take() {
            ask(&mut node, peer, height.saturating_add(1));
        } else {
            node.broadcast(P2PMessage::Consensus(bytes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tx::GovProposal, Config};

    #[test]
    fn certified_handover_uses_parent_voters_until_boundary() {
        use crate::validators::{Action, Operation, EPOCH};
        let keys = [
            BlsKeypair::generate().unwrap(),
            BlsKeypair::generate().unwrap(),
        ];
        let vrfs = keys
            .each_ref()
            .map(|k| VrfKeypair::for_validator(k).unwrap());
        let mut cfg = Config::default();
        cfg.initial_balances.truncate(1);
        cfg.initial_balances
            .extend(keys.iter().map(|k| (hex::encode(k.public_bytes()), 100)));
        cfg.initial_stakes = vec![(1, 10)];
        cfg.validator_vrf_keys = vec![hex::encode(&vrfs[0].pk)];
        let genesis = [keys[0].public];
        let chain = cfg.genesis_id();
        let mut l = Ledger::new_with_store(
            cfg.initial_balances.iter().map(|v| v.1).collect(),
            None,
            &cfg,
        )
        .unwrap();
        // Certify admission before submitting the bond at the boundary.
        l.set_current_round(EPOCH - 2);
        let mut txs: VecDeque<_> = keys
            .iter()
            .enumerate()
            .map(|(i, k)| {
                Tx::Gov(GovProposal::new(
                    chain,
                    i + 1,
                    "admit_validator 2".into(),
                    k,
                ))
            })
            .collect();
        let bond = Tx::Validator(Action::new(
            chain,
            2,
            0,
            Operation::Bond {
                amount: 20,
                key: vrfs[1].pk.clone(),
                proof: crate::prove_with_context(&vrfs[1], 2, &chain)
                    .unwrap()
                    .proof,
            },
            &keys[1],
        ));
        for height in EPOCH - 1..=EPOCH + 1 {
            let c = Committee::new(&l, &genesis).unwrap();
            assert_eq!(c.keys.len(), if height <= EPOCH { 1 } else { 2 });
            let slot = height * cfg.block_time_secs;
            let leader = c.accounts[c.leader(&l, slot)] - 1;
            let proposal = make_proposal(&l, &Mutex::new(txs), slot, &keys[leader], &vrfs[leader])
                .unwrap()
                .unwrap();
            let mut b = Ballot::new(proposal).unwrap();
            for (i, &account) in c.accounts.iter().enumerate() {
                let msg = vote_bytes(&c.keys[i], &chain, height, slot, &b.id);
                b.add(
                    &c.keys,
                    slot,
                    i,
                    true,
                    sign(&keys[account - 1], &msg, COMMIT),
                );
                if i == 0 && height > EPOCH {
                    assert!(c
                        .verify(&l, &b.certificate(slot, true).unwrap(), slot, COMMIT)
                        .is_err());
                }
            }
            l = c
                .verify(&l, &b.certificate(slot, true).unwrap(), slot, COMMIT)
                .unwrap();
            if height < EPOCH {
                txs = VecDeque::from([bond.clone()]);
                continue;
            }
            txs = VecDeque::from([Tx::Gov(GovProposal::for_epoch(
                chain,
                1,
                1,
                "set_min_fee 9".into(),
                &keys[0],
            ))]);
        }
        assert_eq!(l.current_round, EPOCH + 1);
        assert_eq!(l.stakes[2], 20);
    }

    #[test]
    fn identity_quorum_replay_and_durable_lock() {
        let keys: Vec<_> = (0..4).map(|_| BlsKeypair::generate().unwrap()).collect();
        let public: Vec<_> = keys.iter().map(|k| k.public).collect();
        let mut cfg = Config::default();
        cfg.block_time_secs = 2;
        cfg.initial_balances.truncate(1);
        cfg.initial_balances
            .extend(keys.iter().map(|k| (hex::encode(k.public_bytes()), 100)));
        cfg.initial_stakes = (1..=4).map(|i| (i, 10)).collect();
        cfg.validator_vrf_keys = keys
            .iter()
            .map(|k| hex::encode(&VrfKeypair::for_validator(k).unwrap().pk))
            .collect();
        let ledger = Ledger::new_with_store(
            cfg.initial_balances.iter().map(|x| x.1).collect(),
            None,
            &cfg,
        )
        .unwrap();
        let committee = Committee::new(&ledger, &public).unwrap();
        let queue = Mutex::new(VecDeque::from([Tx::Gov(GovProposal::for_epoch(
            cfg.genesis_id(),
            1,
            0,
            "set_min_fee 7".into(),
            &keys[0],
        ))]));
        let propose = |i: usize| {
            make_proposal(
                &ledger,
                &queue,
                8,
                &keys[0],
                &VrfKeypair::for_validator(&keys[i]).unwrap(),
            )
            .unwrap()
            .unwrap()
        };
        assert!(committee.stage(&ledger, &propose(1), 8).is_err());
        let mut b = Ballot::new(propose(0)).unwrap();
        let id = b.id;
        let message = |i: usize| vote_bytes(&public[i], &ledger.genesis_id(), 1, 8, &id);
        for i in [0, 1, 1, 2] {
            b.add(
                &public,
                8,
                i,
                true,
                sign(&keys[i.min(1)], &message(i), COMMIT),
            );
        }
        assert_eq!(b.commit.len(), 2);
        assert!(committee
            .verify(&ledger, &b.certificate(8, true).unwrap(), 8, COMMIT)
            .is_err());
        b.add(&public, 8, 2, true, sign(&keys[2], &message(2), COMMIT));
        let cert = b.certificate(8, true).unwrap();
        assert_eq!(cert.signers[0], 0b111);
        assert_eq!(cert.signature.len(), 96);
        let mut corrupted = cert.clone();
        corrupted.signature[0] ^= 1;
        assert!(committee.verify(&ledger, &corrupted, 8, COMMIT).is_err());
        for mask in [0b011, 0b1011, 0b1111, 0b10000111] {
            let mut forged = cert.clone();
            forged.signers[0] = mask;
            assert!(committee.verify(&ledger, &forged, 8, COMMIT).is_err());
        }
        assert!(committee.verify(&ledger, &cert, 8, PREPARE).is_err());
        assert!(committee.verify(&ledger, &cert, 6, COMMIT).is_err());
        let next = committee.verify(&ledger, &cert, 8, COMMIT).unwrap();
        assert!(committee.verify(&next, &cert, 10, COMMIT).is_err());

        for (i, key) in keys.iter().take(3).enumerate() {
            b.add(&public, 8, i, false, sign(key, &message(i), PREPARE));
        }
        let mut state = Safety::default();
        state.prepare(8, b.id).unwrap();
        assert!(state.prepare(8, [0; 32]).is_err());
        state.lock(b.certificate(8, false).unwrap()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        state
            .flush(Some(&Storage::open(dir.path()).unwrap()))
            .unwrap();
        // sled can hold the exclusive lock briefly after the last handle drops.
        // Reopen the same database, never fall back to a new one.
        let deadline = Instant::now() + Duration::from_secs(2);
        let reopened = loop {
            match Storage::open(dir.path()) {
                Ok(db) => break db,
                Err(YourCoinError::StorageError(e))
                    if e.contains("could not acquire lock") && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(e) => panic!("reopen failed: {e}"),
            }
        };
        let bytes = reopened.vote_state().unwrap().unwrap();
        let mut restored: Safety = decode(&bytes).unwrap();
        assert!(restored.can_commit(8, b.id));
        assert!(!restored.can_commit(8, [0; 32]));
        assert!(restored.prepare(10, [0; 32]).is_err());
        restored.prepare(10, b.id).unwrap();
        assert!(!restored.can_commit(8, b.id));
    }
}

/// The checkpoint digest authenticates the state. A single tip certificate
/// cannot independently prove the succession of historical committees.
pub(crate) fn check_tip(l: &Ledger, bytes: &[u8]) -> Result<()> {
    let Wire::Final(c) = decode(bytes)? else {
        return Err(invalid());
    };
    let b = c.proposal.block;
    if b.chain != l.genesis_id()
        || b.height != l.current_round
        || b.slot != l.chain.slot
        || b.id()? != l.chain.tip
    {
        return Err(invalid());
    }
    Ok(())
}
