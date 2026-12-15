use super::*;
use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Extension, State},
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};

/// PEM strings provided by the host for the local registration response.
pub struct Registration {
    pub certificate_pem: String,
    pub private_key: String,
}

pub(super) async fn serve(
    stream: tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
    router: Router,
    addr: SocketAddr,
) {
    let service = TowerToHyperService::new(router.layer(Extension(addr)));
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

fn ota(body: &Value) -> Value {
    let module = &body["isModule"];
    let module = if module.is_null() || module == "" || module == false || module == 0 {
        json!("0")
    } else {
        module.clone()
    };
    json!({
        "errorCode": "0", "msg": "success", "reason": "success",
        "data": {
            "isModule": module, "hasNew": "0", "md5": "", "productName": "",
            "sn8": "", "url": "", "version": "", "forceUpdate": "",
            "fwSign": "", "sh256": "", "rsaSign": ""
        }
    })
}
fn invalid_label() -> Response {
    // Match Express production errors without revealing a stack or the request.
    let page = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Error</title>
</head>
<body>
<pre>Bad Request</pre>
</body>
</html>
"#;
    (StatusCode::BAD_REQUEST, axum::response::Html(page)).into_response()
}

fn ok() -> Value {
    json!({"msg":"OK","code":"0"})
}
/// These two paths are also available on the main HTTP server.
pub fn ota_routes() -> Router {
    Router::new()
        .route(
            "/v1/ota/version/check",
            post(|Json(body): Json<Value>| async move { Json(ota(&body)) }),
        )
        .route("/v1/ota/status/update", post(|| async { Json(ok()) }))
}
#[derive(Clone)]
struct Cloud {
    registration: Arc<Registration>,
    events: mpsc::Sender<Event>,
}
pub(super) fn routes(registration: Registration, events: mpsc::Sender<Event>) -> Router {
    Router::new()
        .fallback(handle)
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .with_state(Cloud {
            registration: Arc::new(registration),
            events,
        })
}

async fn handle(
    State(cloud): State<Cloud>,
    Extension(addr): Extension<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    let host = header("host").split(':').next().unwrap_or_default();
    let nonce = header("nonce");
    let path = uri
        .path()
        .strip_suffix('/')
        .filter(|p| !p.is_empty())
        .unwrap_or(uri.path());
    let mut body = if header("content-type").starts_with("application/json") && !bytes.is_empty() {
        let Ok(data) = serde_json::from_slice::<Value>(&bytes) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        if !data.is_object() && !data.is_array() {
            return StatusCode::BAD_REQUEST.into_response();
        }
        data
    } else {
        Value::Null
    };
    if method == Method::GET
        && path == "/"
        && (host.ends_with("ipify.org") || host.ends_with("ipify.cn") || host == "127.000.13.37")
    {
        return addr.ip().to_string().into_response();
    }
    if method == Method::GET && path == "/m7-server/actuator/health/ping" {
        return Json(json!({"status":"UP"})).into_response();
    }
    if method == Method::PUT && path == "/_valetudo/fileUpload" {
        return StatusCode::OK.into_response();
    }
    if method != Method::POST {
        return Json(ok()).into_response();
    }
    // Express matches a single segment first, then decodes its value.
    // A literal slash separates routes while %2F belongs to the label.
    let mut target = false;
    let part = match path {
        "/v1/dev2pro/m7/map/part/upload" => {
            Some(body.get_mut("mapPart").map(Value::take).unwrap_or_default())
        }
        "/v1/dev2pro/cruise/list/points" => Some(json!("points")),
        _ => {
            let suffix = path
                .strip_prefix("/v1/dev2pro/m7/map/list/")
                .unwrap_or_default();
            let (prefix, segment) = if let Some(name) = suffix.strip_prefix("mop/") {
                (Some("mop_"), name)
            } else if let Some(name) = suffix.strip_prefix("target/") {
                (None, name)
            } else {
                (Some(""), suffix)
            };
            if segment.is_empty() || segment.contains('/') {
                None
            } else {
                if segment.split('%').skip(1).any(|part| {
                    !part
                        .as_bytes()
                        .get(..2)
                        .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
                }) {
                    return invalid_label();
                }
                let Ok(name) = percent_encoding::percent_decode_str(segment).decode_utf8() else {
                    return invalid_label();
                };
                target = prefix.is_none();
                prefix.map(|prefix| json!(format!("{prefix}{name}")))
            }
        }
    };
    let mut take = |key: &str| body.get_mut(key).map(Value::take).unwrap_or_default();
    let event = if path == "/logService/v1/dev/event-tracking" {
        Some(Event::Tracking(take("type"), take("value")))
    } else {
        part.map(|k| Event::Upload(k, take("data")))
    };
    if let Some(event) = event {
        return if cloud.events.try_send(event).is_ok() {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        }
        .into_response();
    }
    let url = || {
        format!(
            "https://{host}/_valetudo/fileUpload?ts={}",
            chrono::Utc::now().timestamp_millis()
        )
    };
    let response = match path {
        "/acl/device/register" => {
            let http = format!("http://{host}");
            let mut reply = json!({
                "errorCode":"0", "msg":"success",
                "data": {
                    "deviceId": body["uuid"],
                    "mqttInfo": {
                        "clientId":body["uuid"], "serverAddress":host, "authType":1,
                        "certificatePem":cloud.registration.certificate_pem,
                        "privateKey":cloud.registration.private_key
                    },
                    "extra": {
                        "mapHost":http, "otaHost":http, "logHost":http,
                        "voiceHost":http, "videoHost":format!("https://{host}")
                    }
                }
            });
            if body.get("uuid").is_none() {
                reply["data"].as_object_mut().unwrap().remove("deviceId");
                reply["data"]["mqttInfo"]
                    .as_object_mut()
                    .unwrap()
                    .remove("clientId");
            }
            reply
        }
        "/v1/dev2pro/m7/map/part/get" if body["mapPart"] == "semantic_node_config" => {
            json!({"data":{"uploadDataPeriodInSeconds":{"highFrequency":2,"lowFrequency":60}}})
        }
        "/v1/dev2pro/m7/map/part/get" => json!({"data":{}}),
        "/v1/dev2pro/m7/voice/check" => {
            json!({"code":"0","data":"","md5":"","msg":"OK","nonce":nonce,"voiceId":""})
        }
        "/package-management/v1/dev2pro/check" => {
            json!({"code":"0","msg":"OK","nonce":nonce,"data":null})
        }
        "/v1/ota/version/check" => ota(&body),
        "/v3/dev2pro/login" => json!({"data":"i-am-not-a-token"}),
        "/v3/dev2pro/ability" => json!({"data":{"videoImageEnc":false}}),
        "/v3/dev2pro/enc/persistent/key" | "/v3/dev2pro/enc/rtc/key" => {
            // Firmware expects the local cloud's fixed zero key and IV, CBC wrapped.
            let iv = [0u8; 16];
            let encrypted =
                cbc::Encryptor::<aes::Aes128>::new(b"Midea@api-device".into(), (&iv).into())
                    .encrypt_padded_vec_mut::<Pkcs7>(&[0; 32]);
            json!({"code":"0","msg":"success","requestId":hex::encode(iv),"data":STANDARD.encode(encrypted)})
        }
        "/v3/dev2pro/robot/event" | "/v3/dev2pro/m7/work/status/upload/proto" => {
            return StatusCode::OK.into_response();
        }
        "/v1/biz/file/device/uploadFileUrl" => json!({"code":"0","msg":"OK","data":{"url":url()}}),
        "/sts/files/device-diagnoses" => {
            json!({"errorCode":"0","data":{"url":url()},"nonce":Uuid::new_v4().to_string()})
        }
        "/v1/dev/feedback/log/config" => json!({}),
        _ if target => {
            return StatusCode::OK.into_response();
        }
        _ => ok(),
    };
    Json(response).into_response()
}

#[cfg(all(test, feature = "roborock"))]
mod replay;
