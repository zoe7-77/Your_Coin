use crate::error::{Result, YourCoinError};
use hyper::service::{make_service_fn, service_fn};
use hyper::{Body, Request, Response, Server};
use prometheus::{Encoder, IntCounter, Registry, TextEncoder};

#[derive(Clone)]
pub struct Metrics {
    pub blocks: IntCounter,
    pub txs: IntCounter,
}

impl Metrics {
    pub fn new(registry: &Registry) -> Result<Self> {
        let blocks = IntCounter::new("blocks_produced", "Blocks produced")
            .map_err(|e| YourCoinError::Unknown(e.to_string()))?;
        let txs = IntCounter::new("tx_processed", "Transactions processed")
            .map_err(|e| YourCoinError::Unknown(e.to_string()))?;
        registry
            .register(Box::new(blocks.clone()))
            .map_err(|e| YourCoinError::Unknown(e.to_string()))?;
        registry
            .register(Box::new(txs.clone()))
            .map_err(|e| YourCoinError::Unknown(e.to_string()))?;
        Ok(Self { blocks, txs })
    }
}

pub async fn start_server(port: u16, registry: Registry) {
    let make = make_service_fn(move |_| {
        let registry = registry.clone();
        async move {
            Ok::<_, hyper::Error>(service_fn(move |_req: Request<Body>| {
                let registry = registry.clone();
                async move {
                    let encoder = TextEncoder::new();
                    let metric_families = registry.gather();
                    let mut buf = Vec::new();
                    if encoder.encode(&metric_families, &mut buf).is_err() {
                        return Ok::<_, hyper::Error>(
                            Response::builder()
                                .status(hyper::StatusCode::INTERNAL_SERVER_ERROR)
                                .body(Body::from("encode error"))
                                .unwrap(),
                        );
                    }
                    Ok::<_, hyper::Error>(Response::new(Body::from(buf)))
                }
            }))
        }
    });
    let addr = ([127, 0, 0, 1], port).into();
    if let Err(e) = Server::bind(&addr).serve(make).await {
        eprintln!("[Metrics] server error: {:?}", e);
    }
}
