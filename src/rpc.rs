use crate::tx::{GovProposal, TransferTx};
use crate::{Ledger, RegistrationTracker, Storage, Tx};
use hyper::server::conn::AddrStream;
use hyper::service::{make_service_fn, service_fn};
use hyper::{body::HttpBody, Body, Method, Request, Response, Server, StatusCode};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};

const MAX_BODY_LEN: usize = 64 * 1024;

async fn handle_request(
    req: Request<Body>,
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    api_key: String,
    _reg: Arc<RegistrationTracker>,
    store: Storage,
) -> Result<Response<Body>, hyper::Error> {
    match (req.method(), req.uri().path()) {
        (
            &Method::GET,
            path @ ("/wallet/"
            | "/wallet/wallet.js"
            | "/wallet/pkg/your_coin.js"
            | "/wallet/pkg/your_coin_bg.wasm"),
        ) => {
            let (file, mime) = match path {
                "/wallet/" => ("web/index.html", "text/html; charset=utf-8"),
                "/wallet/wallet.js" => ("web/wallet.js", "text/javascript"),
                "/wallet/pkg/your_coin.js" => ("web/pkg/your_coin.js", "text/javascript"),
                _ => ("web/pkg/your_coin_bg.wasm", "application/wasm"),
            };
            let Ok(data) = tokio::fs::read(file).await else {
                return Ok(Response::builder()
                    .status(404)
                    .body(Body::from("Build web/build.sh first"))
                    .unwrap());
            };
            Ok(Response::builder().header("content-type",mime)
                .header("cache-control","no-store")
                .header("x-content-type-options","nosniff")
                .header("content-security-policy","default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src data:; frame-ancestors 'none'; form-action 'none'; base-uri 'none'")
                .body(Body::from(data)).unwrap())
        }
        (&Method::GET, path) if path.starts_with("/balance/") || path.starts_with("/receipt/") => {
            use subtle::ConstantTimeEq;
            let authorized = req
                .headers()
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.as_bytes().ct_eq(api_key.as_bytes()).into())
                .unwrap_or(false);
            if !authorized {
                return Ok(Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .body(Body::from("unauthorized"))
                    .unwrap());
            }
            if let Some(id) = path.strip_prefix("/receipt/") {
                if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Ok(Response::builder().status(400).body(Body::empty()).unwrap());
                }
                return Ok(match store.receipt(id) {
                    Ok(height) => Response::builder()
                        .header("cache-control", "no-store")
                        .body(Body::from(serde_json::json!({"height":height}).to_string()))
                        .unwrap(),
                    Err(_) => Response::builder().status(500).body(Body::empty()).unwrap(),
                });
            }
            let idx: usize = match path.trim_start_matches("/balance/").parse() {
                Ok(i) => i,
                Err(_) => {
                    return Ok(Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .body(Body::from("invalid index"))
                        .unwrap());
                }
            };
            let (bal, nonce) = {
                let led = match ledger.read() {
                    Ok(l) => l,
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::INTERNAL_SERVER_ERROR)
                            .body(Body::from("ledger lock"))
                            .unwrap());
                    }
                };
                if idx >= led.balances.len() {
                    return Ok(Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .body(Body::from("index out of range"))
                        .unwrap());
                }
                let bal = led.balances[idx];
                let nonce = led.nonces[idx].load(Ordering::SeqCst);
                (bal, nonce)
            };
            let body =
                match serde_json::to_vec(&serde_json::json!({"balance": bal, "nonce": nonce})) {
                    Ok(b) => b,
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::INTERNAL_SERVER_ERROR)
                            .body(Body::from("encode error"))
                            .unwrap());
                    }
                };
            Ok(Response::new(Body::from(body)))
        }
        (
            &Method::GET,
            "/status" | "/validators" | "/commitment" | "/governance" | "/wallet/state",
        ) => {
            use ark_serialize::CanonicalSerialize;
            use subtle::ConstantTimeEq;
            let authorized = req
                .headers()
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.as_bytes().ct_eq(api_key.as_bytes()).into())
                .unwrap_or(false);
            if !authorized {
                return Ok(Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .body(Body::from("unauthorized"))
                    .unwrap());
            }
            let mut buf = Vec::new();
            {
                let led = match ledger.read() {
                    Ok(l) => l,
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::INTERNAL_SERVER_ERROR)
                            .body(Body::from("ledger lock"))
                            .unwrap());
                    }
                };
                if req.uri().path() == "/status" {
                    let state = serde_json::json!({"chain":hex::encode(led.genesis_id()),"height":led.current_round,"tip":hex::encode(led.chain.tip)});
                    return Ok(Response::builder()
                        .header("cache-control", "no-store")
                        .header("content-type", "application/json")
                        .body(Body::from(state.to_string()))
                        .unwrap());
                }
                if req.uri().path() == "/validators" {
                    let state = serde_json::json!({"height":led.current_round,"registry":led.chain.registry,"stakes":led.stakes});

                    return Ok(Response::new(Body::from(state.to_string())));
                }
                if req.uri().path() == "/governance" {
                    let state = serde_json::json!({"epoch":led.governance.epoch,"commands":led.governance.commands});
                    return Ok(Response::new(Body::from(state.to_string())));
                }
                if req.uri().path() == "/wallet/state" {
                    if led.commitment.serialize_uncompressed(&mut buf).is_err() {
                        return Ok(Response::builder().status(500).body(Body::empty()).unwrap());
                    }
                    let nonces: Vec<_> = led
                        .nonces
                        .iter()
                        .map(|n| n.load(Ordering::SeqCst))
                        .collect();
                    let accounts = led.owners();
                    let state = serde_json::json!({"chain":led.config.chain_name,"height":led.current_round,
                        "chain_id":led.genesis_id(),"fee":led.config.min_fee,"fee_display":led.config.min_fee.to_string(),"accounts":accounts,"balances":led.balances,"nonces":nonces,
                        "display":led.balances.iter().map(u64::to_string).collect::<Vec<_>>(),
                        "kzg_hash":led.config.kzg_params_hash,"commitment":hex::encode(buf)});
                    return Ok(Response::builder()
                        .header("cache-control", "no-store")
                        .header("content-type", "application/json")
                        .body(Body::from(state.to_string()))
                        .unwrap());
                }
                if led.commitment.serialize_uncompressed(&mut buf).is_err() {
                    return Ok(Response::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .body(Body::from("serialize error"))
                        .unwrap());
                }
            }
            Ok(Response::new(Body::from(hex::encode(buf))))
        }
        (&Method::POST, "/validator" | "/evidence" | "/transfer" | "/governance" | "/register") => {
            use subtle::ConstantTimeEq;
            let authorized = req
                .headers()
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.as_bytes().ct_eq(api_key.as_bytes()).into())
                .unwrap_or(false);
            if !authorized {
                return Ok(Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .body(Body::from("unauthorized"))
                    .unwrap());
            }
            let register = req.uri().path() == "/register";
            let validator = req.uri().path() == "/validator";
            let evidence = req.uri().path() == "/evidence";
            let governance = req.uri().path() == "/governance";
            let mut body = req.into_body();
            let mut whole = Vec::new();
            while let Some(chunk) = body.data().await {
                let chunk = chunk?;
                if chunk.len() > MAX_BODY_LEN - whole.len() {
                    return Ok(Response::builder()
                        .status(StatusCode::PAYLOAD_TOO_LARGE)
                        .body(Body::from("body too large"))
                        .unwrap());
                }
                whole.extend_from_slice(&chunk);
            }
            let parsed = if register {
                serde_json::from_slice(&whole).map(Tx::Register)
            } else if validator {
                serde_json::from_slice(&whole).map(Tx::Validator)
            } else if evidence {
                serde_json::from_slice(&whole).map(Tx::Evidence)
            } else if governance {
                serde_json::from_slice::<GovProposal>(&whole).map(Tx::Gov)
            } else {
                serde_json::from_slice::<TransferTx>(&whole).map(Tx::Transfer)
            };
            let tx = match parsed {
                Ok(t) => t,
                Err(_) => {
                    return Ok(Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .body(Body::from("bad json"))
                        .unwrap());
                }
            };
            // Keep the same parent through admission. The commit path takes
            // these locks in the same order and refreshes the remaining pool.
            let led = match ledger.read() {
                Ok(l) => l,
                Err(_) => {
                    return Ok(Response::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .body(Body::from("ledger lock"))
                        .unwrap());
                }
            };
            let valid = !matches!(&tx,Tx::Transfer(t) if led.current_round>=t.signed_at.saturating_add(crate::tx::TRANSFER_WINDOW))
                && tx.verify(&led).is_ok()
                && bincode::serialized_size(&tx)
                    .is_ok_and(|size| size + 8 <= led.config.max_block_size as u64);
            if !valid {
                return Ok(Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from("invalid tx"))
                    .unwrap());
            }
            match tx_pool.lock() {
                Ok(mut p) => {
                    if !tx.enqueue(&mut p) {
                        return Ok(Response::builder()
                            .status(StatusCode::CONFLICT)
                            .body(Body::from("duplicate or full pool"))
                            .unwrap());
                    }
                }
                Err(_) => {
                    return Ok(Response::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .body(Body::from("tx pool lock"))
                        .unwrap());
                }
            }
            Ok(Response::new(Body::from("ok")))
        }
        _ => Ok(Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("not found"))
            .unwrap()),
    }
}

pub async fn start_rpc_server(
    port: u16,
    api_key: String,
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    reg: Arc<RegistrationTracker>,
    store: Storage,
) {
    let make = make_service_fn(move |conn: &AddrStream| {
        let peer_addr = conn.remote_addr();
        let ledger = ledger.clone();
        let tx_pool = tx_pool.clone();
        let key = api_key.clone();
        let reg = reg.clone();
        let store = store.clone();
        async move {
            let k = key.clone();
            let r = reg.clone();
            let s = store.clone();
            Ok::<_, hyper::Error>(service_fn(move |mut req| {
                req.extensions_mut().insert(peer_addr);
                handle_request(
                    req,
                    ledger.clone(),
                    tx_pool.clone(),
                    k.clone(),
                    r.clone(),
                    s.clone(),
                )
            }))
        }
    });
    let addr = ([127, 0, 0, 1], port).into();
    if let Err(e) = Server::bind(&addr).serve(make).await {
        log::error!("[RPC] server error: {:?}", e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlsKeypair, Config};

    #[tokio::test]
    async fn governance_endpoint_authenticates_and_deduplicates() {
        let key = BlsKeypair::generate().unwrap();
        let cfg = Config {
            initial_balances: vec![(hex::encode(key.public_bytes()), 10)],
            ..Config::default()
        };
        let ledger = Arc::new(RwLock::new(Ledger::new(vec![10], &cfg).unwrap()));
        let pool = Arc::new(Mutex::new(VecDeque::new()));
        let dir = tempfile::tempdir().unwrap();
        let store = Storage::open(dir.path()).unwrap();
        let reg = Arc::new(RegistrationTracker::new());
        let send = |vote: &GovProposal, auth: &str| {
            let request = Request::post("/governance")
                .header("x-api-key", auth)
                .body(Body::from(serde_json::to_vec(vote).unwrap()))
                .unwrap();
            handle_request(
                request,
                ledger.clone(),
                pool.clone(),
                "test".into(),
                reg.clone(),
                store.clone(),
            )
        };
        let mut vote = GovProposal::new(cfg.genesis_id(), 0, "set_min_fee 3".into(), &key);
        assert_eq!(
            send(&vote, "bad").await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(send(&vote, "test").await.unwrap().status(), StatusCode::OK);
        assert_eq!(
            send(&vote, "test").await.unwrap().status(),
            StatusCode::CONFLICT
        );
        vote.cmd = "set_min_fee 5".into();
        assert_eq!(
            send(&vote, "test").await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(pool.lock().unwrap().len(), 1);
    }
}
