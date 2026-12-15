mod body;
mod encoding;
mod files;
mod media;
mod openapi;
mod quota;
mod routes;

use crate::Shared;
use axum::extract::ConnectInfo;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use body::{is_json, parse};
pub(crate) use quota::Limits;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::net::{IpAddr, SocketAddr};
use std::{
    path::PathBuf,
    sync::{LazyLock, atomic::Ordering},
};
use subtle::ConstantTimeEq;
use tower_http::compression::predicate::{DefaultPredicate, Predicate, SizeAbove};
use tower_http::{compression::CompressionLayer, services::ServeDir};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const COMMIT: &str = env!("VALETUDO_COMMIT");
static MESSAGES: LazyLock<Vec<&str>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../backend/lib/webserver/middlewares/res/a-full-commitment.json"
    ))
    .expect("valid bundled header messages")
});
const PAGES: [&str; 5] = [
    include_str!("../../../backend/lib/webserver/res/404/cf.html"),
    include_str!("../../../backend/lib/webserver/res/404/gugl.html"),
    include_str!("../../../backend/lib/webserver/res/404/iis.html"),
    include_str!("../../../backend/lib/webserver/res/404/oracle.html"),
    include_str!("../../../backend/lib/webserver/res/404/tomcat.html"),
];

pub(crate) fn router(server: Shared, assets: PathBuf, model_routes: Router) -> Router {
    let assets = assets.canonicalize().unwrap_or(assets);
    let files_and_models = Router::new()
        .fallback_service(ServeDir::new(&assets).not_found_service(axum::routing::get(not_found)))
        .layer(middleware::from_fn_with_state(
            assets,
            files::static_headers,
        ))
        .merge(model_routes);
    Router::new()
        .fallback_service(files_and_models)
        .layer(middleware::from_fn_with_state(server, headers))
        .layer(
            CompressionLayer::new()
                .quality(tower_http::CompressionLevel::Precise(4))
                .compress_when(DefaultPredicate::new().and(SizeAbove::new(1024))),
        )
}

async fn ssdp(server: &Shared, headers: &HeaderMap) -> Response {
    let authority = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.parse::<axum::http::uri::Authority>().ok());
    let address = authority.as_ref().map_or("127.0.0.1", |h| h.host());
    let body = server.services.lock().await.ssdp_description(address);
    tagged(StatusCode::OK, "text/xml; charset=utf-8", body)
}

async fn not_found() -> Response {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as usize;
    (
        StatusCode::NOT_FOUND,
        axum::response::Html(PAGES[n % PAGES.len()]),
    )
        .into_response()
}

fn credentials(headers: &HeaderMap) -> Option<String> {
    let (scheme, data) = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .trim_matches(' ')
        .split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let data = data.trim_start_matches(' ').trim_end_matches('=');
    // basic-auth validates token68 first. Node's Buffer decoder then
    // accepts both alphabets, skips dots and tildes, and ignores spare bits.
    use base64::engine::general_purpose::{GeneralPurpose, NO_PAD};
    const DECODER: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        NO_PAD.with_decode_allow_trailing_bits(true),
    );
    let mut token = Vec::with_capacity(data.len());
    for byte in data.bytes() {
        match byte {
            b'+' | b'/' | b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => token.push(byte),
            b'-' => token.push(b'+'),
            b'_' => token.push(b'/'),
            b'.' | b'~' => continue,
            _ => return None,
        }
    }
    // A lone final sextet encodes no complete byte.
    if token.len() % 4 == 1 {
        token.pop();
    }
    // Keep invalid UTF-8 out of the credential comparison. A lossy decode
    // can turn distinct passwords into the same replacement character.
    String::from_utf8(DECODER.decode(token).ok()?).ok()
}

// Like express-basic-auth safeCompare, compare input-sized buffers even if
// the lengths differ. The length check also rejects zero-padded prefixes.
fn matches_secret(input: &str, secret: &str) -> subtle::Choice {
    let mut expected = vec![0; input.len()];
    let n = input.len().min(secret.len());
    expected[..n].copy_from_slice(&secret.as_bytes()[..n]);
    input.as_bytes().ct_eq(&expected) & (input.len() as u64).ct_eq(&(secret.len() as u64))
}

fn authorize(auth: &Value, headers: &HeaderMap) -> Result<(), &'static str> {
    if auth["enabled"] == false {
        return Ok(());
    }
    // basic-auth splits at the first colon and its password regexp does
    // not match ECMAScript line terminators.
    let pair = credentials(headers).ok_or("No credentials provided")?;
    let (name, pass) = pair
        .split_once(':')
        .filter(|(_, p)| !p.contains(['\n', '\r', '\u{2028}', '\u{2029}']))
        .ok_or("No credentials provided")?;
    if let (Some(user), Some(password)) = (auth["username"].as_str(), auth["password"].as_str())
        && auth["enabled"] == true
        && bool::from(matches_secret(name, user) & matches_secret(pass, password))
    {
        return Ok(());
    }
    Err("Invalid credentials")
}

fn same_prefix(ip: std::net::Ipv6Addr, address: std::net::Ipv6Addr, prefix: u8) -> bool {
    if !(1..=128).contains(&prefix) {
        return false;
    }
    let mask = u128::MAX << (128 - prefix);
    u128::from(ip) & mask == u128::from(address) & mask
}
pub(super) fn local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(addr) => addr.is_loopback() || addr.is_private(),
        IpAddr::V6(addr) => {
            addr.is_loopback()
                || addr.is_unique_local()
                || addr.is_unicast_link_local()
                || if_addrs::get_if_addrs().is_ok_and(|interfaces| {
                    interfaces.iter().any(|i|{
                matches!(&i.addr,if_addrs::IfAddr::V6(v6) if same_prefix(addr,v6.ip,v6.prefixlen))
            })
                })
        }
    }
}

fn no_cache(headers: &HeaderMap) -> bool {
    headers
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|s| s.trim() == "no-cache"))
}

fn matches_tag(tags: &str, current: &str) -> bool {
    tags == "*"
        || tags.split(',').any(|tag| {
            let tag = tag.trim();
            tag == current
                || tag.strip_prefix("W/") == Some(current)
                || current.strip_prefix("W/") == Some(tag)
        })
}

async fn headers(State(server): State<Shared>, mut req: Request, next: Next) -> Response {
    // express.json runs before all response headers, auth and route matching.
    let mut input = Value::Null;
    if is_json(req.headers())
        && (req.headers().contains_key(header::CONTENT_LENGTH)
            || req.headers().contains_key(header::TRANSFER_ENCODING))
    {
        let body = std::mem::take(req.body_mut());
        match parse(body, req.headers()).await {
            Ok(value) => input = value,
            // The OTA check reads isModule directly, without the API v2
            // nonempty-body validator. Both [] and {} use its default module.
            Err(400)
                if req
                    .uri()
                    .path()
                    .trim_end_matches('/')
                    .eq_ignore_ascii_case("/v1/ota/version/check") =>
            {
                input = serde_json::json!({})
            }
            Err(400) => {}
            Err(408) => {
                let mut response = answer(408, Value::Null);
                response
                    .headers_mut()
                    .insert(header::CONNECTION, HeaderValue::from_static("close"));
                return response;
            }
            Err(_) => return answer(500, Value::Null),
        }
    }
    let i = server.requests.fetch_add(1, Ordering::Relaxed);
    let conditional =
        matches!(*req.method(), Method::GET | Method::HEAD) && !no_cache(req.headers());
    let tags = req.headers().get(header::IF_NONE_MATCH).cloned();
    let is_head = req.method() == Method::HEAD;
    let mut result = dispatch(&server, req, input, next).await;
    if conditional
        && result.status().is_success()
        && let Some(tags) = tags.and_then(|t| t.to_str().ok().map(str::to_owned))
    {
        let etag = result
            .headers()
            .get(header::ETAG)
            .and_then(|t| t.to_str().ok());
        if tags == "*" || etag.is_some_and(|current| matches_tag(&tags, current)) {
            *result.status_mut() = StatusCode::NOT_MODIFIED;
            *result.body_mut() = Body::empty();
            for name in [
                header::CONTENT_TYPE,
                header::CONTENT_LENGTH,
                header::TRANSFER_ENCODING,
                header::VARY,
            ] {
                result.headers_mut().remove(name);
            }
        }
    }
    if is_head {
        use hyper::body::Body as _;
        if let Some(size) = result.body().size_hint().exact() {
            result
                .headers_mut()
                .entry(header::CONTENT_LENGTH)
                .or_insert(size.into());
        }
        *result.body_mut() = Body::empty();
    }
    let h = result.headers_mut();
    if h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ty| {
            ty.starts_with("text/")
                || ty.starts_with("application/json")
                || ty == "application/wasm"
        })
    {
        h.entry(header::VARY)
            .or_insert(HeaderValue::from_static("Accept-Encoding"));
    }
    for (key, value) in [
        ("content-security-policy", "worker-src 'self';"),
        ("server", "Gatling/0.17"),
        ("x-valetudo-version", VERSION),
        ("x-valetudo-commit-id", COMMIT),
        ("x-castrop", "Rauxel"),
        ("x-cq", MESSAGES[i % MESSAGES.len()]),
    ] {
        h.entry(key).or_insert(HeaderValue::from_static(value));
    }
    result
}

fn answer(status: u16, value: Value) -> Response {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let (mime, body) = if value.is_null() {
        (
            "text/plain; charset=utf-8",
            code.canonical_reason().unwrap_or_default().to_owned(),
        )
    } else {
        ("application/json; charset=utf-8", value.to_string())
    };
    tagged(code, mime, body)
}

fn tagged(code: StatusCode, mime: &str, body: String) -> Response {
    let digest = STANDARD_NO_PAD.encode(Sha1::digest(body.as_bytes()));
    let etag = format!("W/\"{:x}-{digest}\"", body.len());
    (
        code,
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::ETAG, etag),
            (header::VARY, "Accept-Encoding".to_string()),
        ],
        body,
    )
        .into_response()
}

async fn dispatch(server: &Shared, req: Request, input: Value, next: Next) -> Response {
    let path = req.uri().path();
    let method = if req.method() == Method::HEAD {
        "GET"
    } else {
        req.method().as_str()
    };
    if server.block_external
        && req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .is_none_or(|peer| !local(peer.0.ip()))
    {
        return (
            StatusCode::IM_A_TEAPOT,
            axum::response::Html("External access to Valetudo is blocked."),
        )
            .into_response();
    }
    if req
        .headers()
        .get(header::AUTHORIZATION)
        .is_some_and(|v| v == "Basic Y3lwaGVycHVua3M6Y3lwaGVycHVua3M=")
    {
        return if req
            .uri()
            .path_and_query()
            .is_some_and(|url| url.as_str() == "/")
        {
            let html = include_str!("../../../backend/lib/webserver/middlewares/res/egg_term.html");
            let mut response =
                (StatusCode::IM_A_TEAPOT, axum::response::Html(html)).into_response();
            let stamp = env!("VALETUDO_EGG_MTIME")
                .parse()
                .expect("build timestamp in nanoseconds");
            files::metadata(
                &mut response,
                html.len() as u64,
                std::time::UNIX_EPOCH + std::time::Duration::from_nanos(stamp),
            );
            response
        } else {
            answer(404, Value::Null)
        };
    }
    let clean = path.strip_suffix('/').unwrap_or(path);
    if clean.eq_ignore_ascii_case("/_killswitch/camera")
        && let Some(robot) = media::camera(server)
    {
        if method == "OPTIONS" {
            return options("GET, HEAD");
        }
        if method == "GET" {
            return server
                .limits
                .camera
                .take()
                .respond(async {
                    media::disable(robot).await;
                    answer(200, Value::Null)
                })
                .await;
        }
    }
    if let Err(msg) = authorize(
        &server.services.lock().await.config()["webserver"]["basicAuth"],
        req.headers(),
    ) {
        let mut response = tagged(
            StatusCode::UNAUTHORIZED,
            "text/html; charset=utf-8",
            msg.to_owned(),
        );
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Basic"));
        return response;
    }
    if *openapi::ENABLED && method == "GET" {
        if clean == "/swagger/openapi.json" {
            return answer(200, openapi::document(server).await);
        }
        if let Some(asset) = openapi::asset(clean) {
            return asset;
        }
    }
    if clean.eq_ignore_ascii_case("/_ssdp/valetudo.xml") && method == "GET" {
        return ssdp(server, req.headers()).await;
    }
    if path
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("/api/v2/"))
    {
        match routes::Route::resolve(server, path, method).await {
            Err(status) => return answer(status, Value::Null),
            Ok(Some(route)) => {
                if method == "OPTIONS" {
                    return options(route.methods);
                }
                if route.methods.split(", ").any(|m| m == method) {
                    if *openapi::ENABLED
                        && let Some(error) = openapi::validate(method, &route.path, &input)
                    {
                        return answer(400, error);
                    }
                    return request(server, method, &route.path, input, req.headers()).await;
                }
            }
            Ok(None) => {}
        }
    }
    let model_path: Option<&str> = match &server.backend {
        #[cfg(feature = "midea")]
        crate::Backend::Live(robot)
            if robot.profile().family() == valetudo_robot::registry::Family::Midea =>
        {
            ["/v1/ota/version/check", "/v1/ota/status/update"]
                .into_iter()
                .find(|p| clean.eq_ignore_ascii_case(p))
        }
        #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
        crate::Backend::Live(_) if clean.eq_ignore_ascii_case("/gslb") => Some("/gslb"),
        _ => None,
    };
    if method == "OPTIONS" {
        return options(if model_path.is_some_and(|p| p.starts_with("/v1/")) {
            "GET, HEAD, POST"
        } else {
            "GET, HEAD"
        });
    }
    let missing = (method != "GET").then(|| missing_write(method, path));
    // Model-specific routers use their own extractors after the global JSON parser.
    let mut req = req;
    if let Some(path) = model_path {
        let uri = req
            .uri()
            .query()
            .map_or_else(|| path.to_owned(), |q| format!("{path}?{q}"));
        if let Ok(uri) = uri.parse() {
            *req.uri_mut() = uri;
        }
    }
    if model_path.is_some() && !input.is_null() {
        let json = input.to_string();
        req.headers_mut().remove(header::CONTENT_ENCODING);
        req.headers_mut().remove(header::TRANSFER_ENCODING);
        req.headers_mut()
            .insert(header::CONTENT_LENGTH, json.len().into());
        *req.body_mut() = Body::from(json);
    }
    let res = next.run(req).await;
    if res.status() == StatusCode::METHOD_NOT_ALLOWED {
        return match missing {
            Some(response) => response,
            None => not_found().await,
        };
    }
    if model_path.is_some() {
        if res.status().is_client_error() {
            return answer(500, Value::Null);
        }
        let code = res.status();
        let mime = if code == StatusCode::NOT_IMPLEMENTED {
            "text/html; charset=utf-8"
        } else {
            "application/json; charset=utf-8"
        };
        return match to_bytes(res.into_body(), 1024 * 1024).await {
            Ok(data) => tagged(code, mime, String::from_utf8_lossy(&data).into_owned()),
            Err(_) => answer(500, Value::Null),
        };
    }
    res
}

fn options(methods: &'static str) -> Response {
    (
        [
            (header::ALLOW, methods),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_TYPE, "text/plain"),
        ],
        methods,
    )
        .into_response()
}

fn escape_html(path: &str) -> String {
    path.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace(char::from(39), "&#39;")
}

fn missing_write(method: &str, path: &str) -> Response {
    let path = escape_html(path);
    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Error</title>
</head>
<body>
<pre>Cannot {method} {path}</pre>
</body>
</html>
"#
    );
    (
        StatusCode::NOT_FOUND,
        [
            ("content-security-policy", "default-src 'none'"),
            ("x-content-type-options", "nosniff"),
        ],
        axum::response::Html(html),
    )
        .into_response()
}

async fn request(
    server: &Shared,
    method: &str,
    path: &str,
    input: Value,
    headers: &HeaderMap,
) -> Response {
    if method == "GET" {
        if let Some(stream) = server.streams.subscribe(path) {
            return encoding::events(
                stream,
                headers
                    .get(header::ACCEPT_ENCODING)
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or_default(),
            );
        }
        if path == "/api/v2/robot/capabilities/DuststreamingCapability/stream" {
            return media::stream(server).await;
        }
        if let Some(id) =
            path.strip_prefix("/api/v2/robot/capabilities/ObstacleImagesCapability/img/")
        {
            return media::image(server, id).await;
        }
        if path == "/api/v2/valetudo/log/content" {
            let server = server.clone();
            return server
                .limits
                .log
                .take()
                .respond(async move {
                    tokio::task::spawn_blocking(move || server.streams.content())
                        .await
                        .map_or_else(
                            |_| answer(500, Value::Null),
                            |(data, time)| files::log(data, time, headers),
                        )
                })
                .await;
        }
    }
    if matches!(method, "PUT" | "POST") && input.is_null() {
        return answer(400, Value::Null);
    }
    let output = server.request(method, path, &input).await;
    if method == "PUT"
        && path == "/api/v2/valetudo/config/duststreaming"
        && input["enabled"] == false
        && matches!(output, Some((200, _)))
        && let Some(robot) = media::camera(server)
    {
        media::disable(robot).await;
    }
    if method != "GET" {
        if let Some((status, response)) = &output {
            let level = if *status >= 400 { "warn" } else { "debug" };
            // Only log known updater commands and their static rejection reasons.
            // Unknown user input may contain credentials or forged log lines.
            let message = match (
                method,
                path.trim_end_matches('/'),
                status,
                input["action"].as_str(),
                response.as_str(),
            ) {
                (
                    "PUT",
                    "/api/v2/updater",
                    400,
                    Some(action @ ("check" | "download" | "apply")),
                    Some(reason),
                ) => format!(
                    r#"Error while executing action "{action}" for Updater Error: {reason}"#
                ),
                _ => format!("HTTP {method} completed with status {status}"),
            };
            server.streams.record(level, &message);
        }
        server.sync_simulator().await;
    }
    match output {
        Some((500, Value::String(message)))
            if matches!(
                path,
                "/api/v2/robot/state"
                    | "/api/v2/robot/state/attributes"
                    | "/api/v2/robot/state/map"
            ) || path.starts_with("/api/v2/events/") =>
        {
            // These Express routes use send(err.toString()) instead of json().
            tagged(
                StatusCode::INTERNAL_SERVER_ERROR,
                "text/html; charset=utf-8",
                message,
            )
        }
        Some((status, v)) => answer(status, v),
        None => not_found().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn local_ipv6_uses_only_the_interface_prefix() {
        let address = "2001:db8:1::5".parse().unwrap();
        assert!(same_prefix("2001:db8:1::7".parse().unwrap(), address, 64));
        assert!(!same_prefix("2001:db8:2::7".parse().unwrap(), address, 64));
        assert!(!same_prefix(address, address, 0));
        assert!(same_prefix(address, address, 128));
        assert!(!same_prefix("2001:db8:1::6".parse().unwrap(), address, 128));
    }
    #[test]
    fn basic_auth_token68_matches_node_decoding() {
        // Synthetic vectors from basic-auth.parse and express-basic-auth.safeCompare.
        let mut headers = HeaderMap::new();
        for (header, name, password) in [
            ("Basic bGFiOm9r", "lab", "ok"),
            ("Basic bGFiOm9rA", "lab", "ok"),
            ("Basic b.GFiOm~9r===", "lab", "ok"),
            ("  BaSiC  bGFiOm9r==  ", "lab", "ok"),
            ("Basic bGFiOmZ=", "lab", "f"),
            ("Basic w7w68J-Riw", "ü", "👋"),
            ("Basic w7_DvzrDv8O/", "ÿÿ", "ÿÿ"),
            ("Basic eDp5Ono=", "x", "y:z"),
        ] {
            headers.insert(header::AUTHORIZATION, HeaderValue::from_static(header));
            let mut cfg = json!({"enabled":true,"username":name,"password":password});
            assert_eq!(authorize(&cfg, &headers), Ok(()), "{header}");
            cfg["password"] = json!(format!("{password}x"));
            assert_eq!(authorize(&cfg, &headers), Err("Invalid credentials"));
        }
    }

    #[test]
    fn basic_auth_rejects_invalid_tokens_and_incomplete_pairs() {
        let cfg = json!({"enabled":true,"username":"lab","password":"ok"});
        let mut headers = HeaderMap::new();
        for value in [
            "Basic bGFi Om9r",
            "Basic\tbGFiOm9r",
            "Basic bGFiOm9r=Z",
            "Bearer bGFiOm9r",
            "Basic bGFiOm9r!",
            "Basic YWJj",
            "Basic YTpiCg==",
            "Basic YTrigKg=",
            "Basic ===",
        ] {
            headers.insert(header::AUTHORIZATION, HeaderValue::from_static(value));
            assert_eq!(authorize(&cfg, &headers), Err("No credentials provided"));
        }
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic YTr/"),
        );
        let cfg = json!({"enabled":true,"username":"a","password":"\u{fffd}"});
        assert!(authorize(&cfg, &headers).is_err());
    }

    #[test]
    fn basic_credentials_require_a_valid_pair() {
        let cfg = json!({"enabled":true,"username":"local","password":"a:b"});
        let mut headers = HeaderMap::new();
        assert!(authorize(&cfg, &headers).is_err());
        for (userpass, pass) in [
            ("local:a", false),
            ("local:a:b\0", false),
            ("local\0:a:b", false),
            ("local:a:b", true),
            ("other:a:b", false),
        ] {
            headers.insert(
                header::AUTHORIZATION,
                format!(
                    "Basic {}",
                    base64::engine::general_purpose::STANDARD.encode(userpass)
                )
                .parse()
                .unwrap(),
            );
            assert_eq!(authorize(&cfg, &headers).is_ok(), pass);
        }
    }
    #[tokio::test(start_paused = true)]
    async fn partial_json_body_expires_without_waiting_for_eof() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let body = Body::from_stream(async_stream::stream! {
            yield Ok::<_, std::io::Error>("{");
            std::future::pending::<()>().await;
        });
        let start = tokio::time::Instant::now();
        assert_eq!(parse(body, &headers).await, Err(408));
        assert_eq!(start.elapsed(), std::time::Duration::from_secs(300));
    }

    #[tokio::test]
    async fn rejects_empty_and_oversized_input() {
        let mut h = HeaderMap::new();
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        for (payload, err) in [
            ("{}".to_owned(), 400),
            ("{".to_owned(), 500),
            ("x".repeat(102401), 413),
        ] {
            assert_eq!(parse(Body::from(payload), &h).await, Err(err));
        }
    }
}
