//! HTTP endpoints used alongside dummycloud. The caller owns listener lifecycle.
use super::Config;
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, Query},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, put},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::timeout};

impl Config {
    /// Mount on the main HTTP service. This route is separate from the FDS port.
    pub fn gslb_router(&self) -> Router {
        gslb_router(
            self.advertised_ip,
            self.advertised_port.unwrap_or(self.cloud_bind.port()),
            self.cloud_secret,
        )
    }
}

pub(crate) fn gslb_router(ip: std::net::Ipv4Addr, port: u16, key: [u8; 16]) -> Router {
    Router::new().route(
        "/gslb",
        get(
            move |Query(query): Query<HashMap<String, String>>| async move {
                if query.get("dm").is_some_and(|s| s == "ott.io.mi.com") {
                    return (StatusCode::NOT_IMPLEMENTED, "miio/tcp not implemented")
                        .into_response();
                }
                let info = json!({"host_list":[{"ip":ip,"port":port}],"enable":1});
                let mut mac =
                    Hmac::<Sha256>::new_from_slice(&key).expect("HMAC accepts any key length");
                mac.update(info.to_string().as_bytes());
                let signature = STANDARD.encode(mac.finalize().into_bytes());
                let mut body = json!({"info":info});
                if let Some(ts) = query.get("timestamp") {
                    body["timestamp"] = json!(ts)
                }
                body["sign"] = json!(signature);
                Json(body).into_response()
            },
        ),
    )
}

#[derive(Debug)]
pub struct Upload {
    pub filename: Option<String>,
    pub query: HashMap<String, String>,
    pub data: axum::body::Bytes,
}

/// Mount on the upload listener. The callback can enqueue parsing or finish it
/// before acknowledging the PUT. Keep at most two concurrent uploads per robot.
pub fn upload_router<F, Fut>(handle: F) -> Router
where
    F: Fn(Upload) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    const LIMIT: usize = 4 * 1024 * 1024;
    let slots = Arc::new(Semaphore::new(2));
    let handler = move |Path(params): Path<HashMap<String, String>>,
                        Query(query): Query<HashMap<String, String>>,
                        headers: HeaderMap,
                        body: Body| {
        let slots = slots.clone();
        let handle = handle.clone();
        async move {
            let Ok(_permit) = slots.acquire().await else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            let size = headers
                .get(header::CONTENT_LENGTH)
                .and_then(|h| h.to_str().ok())
                .and_then(|h| h.parse::<usize>().ok());
            let Some(size) = size.filter(|n| *n < LIMIT) else {
                return [(header::CONNECTION, "close")].into_response();
            };
            let work = async move {
                let Ok(data) = to_bytes(body, size).await else {
                    return StatusCode::BAD_REQUEST.into_response();
                };
                if data.len() != size {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                handle(Upload {
                    filename: params.get("filename").cloned(),
                    query,
                    data,
                })
                .await;
                "OK".into_response()
            };
            timeout(Duration::from_secs(3), work)
                .await
                .unwrap_or_else(|_| [(header::CONNECTION, "close")].into_response())
        }
    };
    Router::new()
        .route("/api/miio/fds_upload_handler", put(handler.clone()))
        .route("/api/miio/fds_upload_handler/{filename}", put(handler))
}
