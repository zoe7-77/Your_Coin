use crate::tx::TransferTx;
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
    reg: Arc<RegistrationTracker>,
    store: Storage,
) -> Result<Response<Body>, hyper::Error> {
    match (req.method(), req.uri().path()) {
        (&Method::GET, path) if path.starts_with("/balance/") => {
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
        (&Method::GET, "/commitment") => {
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
                if led.commitment.serialize_uncompressed(&mut buf).is_err() {
                    return Ok(Response::builder()
                        .status(StatusCode::INTERNAL_SERVER_ERROR)
                        .body(Body::from("serialize error"))
                        .unwrap());
                }
            }
            Ok(Response::new(Body::from(hex::encode(buf))))
        }
        (&Method::POST, "/register") => {
            use std::net::SocketAddr;
            let ip = req
                .extensions()
                .get::<SocketAddr>()
                .map(|addr| addr.ip().to_string())
                .unwrap_or_else(|| "0.0.0.0".to_string());
            let reward = match reg.register(ip.as_str()) {
                Some(r) => r,
                None => {
                    return Ok(Response::builder()
                        .status(StatusCode::FORBIDDEN)
                        .body(Body::from("ip limit"))
                        .unwrap())
                }
            };
            let idx = {
                let mut led = match ledger.write() {
                    Ok(l) => l,
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::INTERNAL_SERVER_ERROR)
                            .body(Body::from("ledger lock"))
                            .unwrap());
                    }
                };
                match led.create_account_from_genesis(reward) {
                    Ok(i) => {
                        let _ = store.save_balances(&led.balances);
                        let nonce_vals: Vec<u64> = led
                            .nonces
                            .iter()
                            .map(|n| n.load(Ordering::SeqCst))
                            .collect();
                        let _ = store.save_nonces(&nonce_vals);
                        i
                    }
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::INTERNAL_SERVER_ERROR)
                            .body(Body::from("ledger error"))
                            .unwrap());
                    }
                }
            };
            if let Err(e) = reg.save_to_storage(&store) {
                log::error!("[RPC] save registration failed: {:?}", e);
            }
            let body =
                serde_json::to_vec(&serde_json::json!({"account": idx, "reward": reward})).unwrap();
            Ok(Response::new(Body::from(body)))
        }
        (&Method::POST, "/transfer") => {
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
            if let Some(hint) = req.body().size_hint().upper() {
                if hint as usize > MAX_BODY_LEN {
                    return Ok(Response::builder()
                        .status(StatusCode::PAYLOAD_TOO_LARGE)
                        .body(Body::from("body too large"))
                        .unwrap());
                }
            }
            let whole = hyper::body::to_bytes(req.into_body()).await?;
            if whole.len() > MAX_BODY_LEN {
                return Ok(Response::builder()
                    .status(StatusCode::PAYLOAD_TOO_LARGE)
                    .body(Body::from("body too large"))
                    .unwrap());
            }
            let tx: TransferTx = match serde_json::from_slice(&whole) {
                Ok(t) => t,
                Err(_) => {
                    return Ok(Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .body(Body::from("bad json"))
                        .unwrap());
                }
            };
            let valid = {
                let led = match ledger.read() {
                    Ok(l) => l,
                    Err(_) => {
                        return Ok(Response::builder()
                            .status(StatusCode::INTERNAL_SERVER_ERROR)
                            .body(Body::from("ledger lock"))
                            .unwrap());
                    }
                };
                tx.verify(&led).is_ok()
            };
            if !valid {
                return Ok(Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .body(Body::from("invalid tx"))
                    .unwrap());
            }
            match tx_pool.lock() {
                Ok(mut p) => p.push_back(Tx::Transfer(tx)),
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
