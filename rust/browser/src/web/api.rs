//! Shared GETs, cache freshness, successful response version checks and named SSE.
use super::window;
use crate::{editor::Command, shell::Stream};
use futures_util::future::{FutureExt, LocalBoxFuture, Shared};
use gloo_events::EventListener;
use gloo_timers::{callback::Timeout, future::TimeoutFuture};
use serde_json::Value;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    EventSource, EventSourceInit, Headers, MessageEvent, RequestCredentials, RequestInit, Response,
};

pub const CAPS: &str = "/robot/capabilities";
pub const INFO: &str = "/valetudo";
pub const VERSION: &str = "/valetudo/version";
pub const WIFI: &str = "/robot/capabilities/WifiConfigurationCapability";
pub const SCAN: &str = "/robot/capabilities/WifiScanCapability";
pub const CAMERA_PROPS: &str = "/robot/capabilities/DuststreamingCapability/properties";
pub const CAMERA: &str = "/valetudo/config/duststreaming";
pub const AUTH: &str = "/valetudo/config/interfaces/http/auth/basic";
pub const MQTT: &str = "/valetudo/config/interfaces/mqtt";
pub const NTP: &str = "/ntpclient/config";
pub const NETWORK: &str = "/networkadvertisement/config";
pub const NAME: &str = "/valetudo/config/customizations";
pub const UPDATE: &str = "/updater/config";
pub const PERSIST: &str = "/robot/capabilities/PersistentMapControlCapability";
pub const TIMERS: &str = "/timers";
pub const EVENTS: &str = "/events";
pub type Reply = Result<Rc<Value>, String>;
type Pending = Shared<LocalBoxFuture<'static, Reply>>;

#[derive(Default)]
struct Query {
    updated: f64,
    data: Option<Rc<Value>>,
    pending: Option<Pending>,
    generation: u64,
    log_events: Vec<String>,
    log_bytes: usize,
    expiry: Option<Timeout>,
}
impl Query {
    fn store(&mut self, value: Rc<Value>) {
        self.data = Some(value);
        self.updated = js_sys::Date::now();
        self.pending = None;
        self.generation += 1;
    }
}

thread_local! {
    static CACHE:RefCell<HashMap<String,Query>>=RefCell::default();
    static COMMIT:RefCell<Option<String>>=const {RefCell::new(None)};
    static STREAMS:RefCell<HashMap<Stream,Subscription>>=RefCell::default();
}

enum Request<'a> {
    Get,
    Put(&'a Value),
    Post(&'a Value),
    Delete,
    MapAction(&'a Command),
}

async fn request(path: &str, request: Request<'_>) -> Reply {
    let (method, body) = match request {
        Request::Post(body) => ("POST", Some(body)),
        Request::Delete => ("DELETE", None),
        Request::Get => ("GET", None),
        Request::Put(body) => ("PUT", Some(body)),
        Request::MapAction(cmd) => ("PUT", Some(&cmd.body)),
    };
    let init = RequestInit::new();
    init.set_method(method);
    init.set_credentials(RequestCredentials::SameOrigin);
    let failure = |_| format!("Network error requesting {path}");
    let headers = Headers::new().map_err(failure)?;
    headers
        .set("Accept", "application/json, text/plain, */*")
        .map_err(failure)?;
    // The query cache decides when a snapshot is fresh. On an actual
    // network read, revalidate even when the server supplied an ETag.
    if method == "GET" {
        headers.set("Cache-Control", "no-cache").map_err(failure)?;
    }
    if let Some(data) = body {
        headers
            .set("Content-Type", "application/json")
            .map_err(failure)?;
        init.set_body(&data.to_string().into());
    }
    let log = method == "GET" && path == Stream::Log.path();
    // One extra byte lets limit_log discard the first incomplete line.
    if log {
        headers
            .set("Range", &format!("bytes=-{}", crate::shell::LOG_BYTES + 1))
            .map_err(failure)?;
    }
    let fetch = || {
        init.set_headers(&headers);
        JsFuture::from(window().fetch_with_str_and_init(&format!("./api/v2{path}"), &init))
    };
    let mut res: Response = fetch()
        .await
        .map_err(failure)?
        .dyn_into()
        .map_err(failure)?;
    // Valetudo maps Express range errors to 500 but preserves Content-Range.
    // Retry only an unsatisfiable suffix, never unrelated server failures.
    if log
        && (res.status() == 416
            || (res.status() == 500
                && res
                    .headers()
                    .get("Content-Range")
                    .map_err(failure)?
                    .is_some_and(|value| value.starts_with("bytes */"))))
    {
        headers.delete("Range").map_err(failure)?;
        res = fetch()
            .await
            .map_err(failure)?
            .dyn_into()
            .map_err(failure)?;
    }
    if !res.ok() {
        if method == "PUT"
            && path != WIFI
            && (path.starts_with("/robot/capabilities/") || path == "/updater")
            && let Ok(body) = JsFuture::from(res.text().map_err(failure)?).await
            && let Some(message) = body.as_string().filter(|s| !s.trim().is_empty())
        {
            return Err(if path == "/updater" {
                serde_json::from_str::<String>(&message).unwrap_or(message)
            } else {
                message
            });
        }
        return Err(format!("HTTP {} requesting {path}", res.status()));
    }
    if let Ok(Some(id)) = res.headers().get("x-valetudo-commit-id")
        && !id.is_empty()
    {
        COMMIT.with_borrow_mut(|known| {
            if known.as_deref().is_some_and(|v| v != "unknown" && v != id) {
                let _ = window().location().reload();
            }
            *known = Some(id);
        });
    }
    let mut text = JsFuture::from(res.text().map_err(failure)?)
        .await
        .map_err(failure)?
        .as_string()
        .unwrap_or_default();
    if path == Stream::Log.path() {
        crate::shell::limit_log(&mut text);
        return Ok(Rc::new(Value::String(text)));
    }
    if method != "GET" {
        if res.status() != 200 {
            // The original map client uses axios success semantics except
            // for material changes, which explicitly require HTTP 200.
            match request {
                Request::MapAction(cmd) if cmd.capability == "MapSegmentMaterialControl" => {
                    return Err("Could not set segment material".into());
                }
                Request::Put(_) if path == "/updater" => {}
                Request::MapAction(_) | Request::Delete => {}
                Request::Post(_) => return Err("Could not create timer".into()),
                Request::Put(_) if path.starts_with("/timers/") => {
                    return Err(if path.ends_with("/action") {
                        "Could not send timer action"
                    } else {
                        "Could not update timer"
                    }
                    .into());
                }
                Request::Put(_)
                    if path.starts_with("/robot/capabilities/ConsumableMonitoringCapability/") =>
                {
                    return Err("Could not reset consumable".into());
                }
                Request::Put(_) if path.starts_with("/events/") => {
                    return Err("Could not interact with event".into());
                }
                Request::Put(_)
                    if matches!(
                        path,
                        "/robot/capabilities/QuirksCapability"
                            | "/robot/capabilities/SpeakerTestCapability"
                            | "/robot/capabilities/LocateCapability"
                    ) => {}
                _ => return Err(format!("Unexpected HTTP {} for {path}", res.status())),
            }
        }
        return Ok(Rc::new(Value::Null));
    }
    if path == TIMERS {
        crate::schedule::decode_cards(&text)
    } else {
        serde_json::from_str(&text)
    }
    .map(Rc::new)
    .map_err(|_| format!("Invalid response from {path}"))
}

// QueryClient's default browser gcTime starts when the last observer
// leaves. A new page claims the queries it mounts, including fresh hits.
fn expiry(path: String) -> Timeout {
    Timeout::new(300_000, move || {
        CACHE.with_borrow_mut(|cache| {
            if cache.get(&path).is_some_and(|q| q.pending.is_none()) {
                cache.remove(&path);
            }
        });
    })
}

pub fn leave_page() {
    let embedded = cached(INFO).is_some_and(|info| info["embedded"] == true);
    CACHE.with_borrow_mut(|cache| {
        for (path, q) in cache {
            // These observers live outside the route switch.
            if matches!(path.as_str(), CAPS | INFO | CAMERA | EVENTS) || (embedded && path == WIFI)
            {
                continue;
            }
            q.expiry.get_or_insert_with(|| expiry(path.clone()));
        }
    })
}

pub fn cached(path: &str) -> Option<Rc<Value>> {
    CACHE.with_borrow(|c| c.get(path)?.data.clone())
}
/// A returning observer can render its last snapshot while a manual
/// refresh from the previous mount is still in flight.
pub fn refreshing(path: &str) -> Option<Rc<Value>> {
    CACHE.with_borrow(|cache| {
        let query = cache.get(path)?;
        query.pending.as_ref()?;
        query.data.clone()
    })
}
pub async fn get(path: &str) -> Reply {
    let ttl = match path {
        "/robot/capabilities/VoicePackManagementCapability" => 500.,
        "/robot/capabilities/TotalStatisticsCapability" => 60000.,
        "/robot/capabilities/ConsumableMonitoringCapability" => 300000.,
        "/robot/capabilities/QuirksCapability" => 0.,
        EVENTS | "/robot/capabilities/CurrentStatisticsCapability" => 30000.,
        "/robot/capabilities/ManualControlCapability"
        | "/robot/capabilities/HighResolutionManualControlCapability" => 10000.,
        "/robot/state/map" | "/robot/state/attributes" => 1000.,
        "/updater/state" | "/system/host/info" | "/mqtt/status" | "/ntpclient/status" => 5000.,
        TIMERS | "/robot/capabilities/MapSegmentationCapability" | "/system/runtime/info" => 0.,
        _ => f64::INFINITY,
    };
    query(path, ttl, RETRIES).await
}
pub async fn refresh(path: &str) -> Reply {
    query(path, 0., RETRIES).await
}
const RETRIES: &[u32] = &[1000, 2000, 4000];
async fn query(path: &str, ttl: f64, retries: &'static [u32]) -> Reply {
    enum Lookup {
        Hit(Rc<Value>),
        Fetch(Pending),
    }
    let task = CACHE.with_borrow_mut(|c| {
        let q = c.entry(path.to_owned()).or_default();
        q.expiry = None;
        if q.pending.is_none()
            && let Some(value) = &q.data
            && js_sys::Date::now() - q.updated < ttl
        {
            return Lookup::Hit(value.clone());
        }
        let generation = q.generation;
        let task = q.pending.get_or_insert_with(|| {
            let path = path.to_owned();
            async move {
                let mut reply = request(&path, Request::Get).await;
                for &delay in retries {
                    if reply.is_ok() {
                        break;
                    }
                    TimeoutFuture::new(delay).await;
                    if let Some(data) = CACHE.with_borrow(|c| {
                        c.get(&path)
                            .filter(|q| q.generation != generation)?
                            .data
                            .clone()
                    }) {
                        return Ok(data);
                    }
                    reply = request(&path, Request::Get).await;
                }
                CACHE.with_borrow_mut(|c| {
                    if let Some(q) = c.get_mut(&path) {
                        // A newer event or mutation takes precedence over an older GET.
                        if q.generation != generation {
                            if let Some(value) = &q.data {
                                return Ok(value.clone());
                            }
                        } else {
                            q.pending = None;
                            if q.expiry.is_some() {
                                q.expiry = Some(expiry(path.clone()));
                            }
                            if !q.log_events.is_empty() {
                                if let Ok(value) = &mut reply
                                    && let Some(snapshot) = value.as_str()
                                {
                                    *value = Rc::new(Value::String(crate::admin::merge_log(
                                        snapshot,
                                        &q.log_events,
                                    )));
                                }
                                q.log_events.clear();
                                q.log_bytes = 0;
                            }
                            if let Ok(value) = &reply {
                                q.store(value.clone())
                            }
                        }
                    }
                    reply
                })
            }
            .boxed_local()
            .shared()
        });
        Lookup::Fetch(task.clone())
    });
    match task {
        Lookup::Fetch(task) => task.await,
        Lookup::Hit(data) => Ok(data),
    }
}
/// Supersede a GET that may predate the command, keeping the last visible
/// snapshot while the new request runs. A later SSE event still wins.
pub async fn after_command(path: &str) -> Reply {
    supersede(path);
    refresh(path).await
}

/// The original fetching mutations make one direct GET after the write.
/// Unlike a mounted query, a failed readback rejects the mutation immediately.
pub async fn readback(path: &str) -> Reply {
    supersede(path);
    query(path, 0., &[]).await
}

fn supersede(path: &str) {
    CACHE.with_borrow_mut(|c| {
        if let Some(q) = c.get_mut(path) {
            q.generation += 1;
            q.pending = None;
        }
    });
}

/// Movement commands leave the enable-state query intact.
pub async fn movement(path: &str, body: Value) -> Result<(), String> {
    request(path, Request::Put(&body)).await.map(|_| ())
}

pub async fn map_action(command: &Command) -> Reply {
    let path = format!("{CAPS}/{}Capability", command.capability);
    request(&path, Request::MapAction(command)).await?;
    after_command(Stream::Attributes.path()).await
}

pub async fn create_timer(body: &Value) -> Reply {
    request(TIMERS, Request::Post(body)).await?;
    readback(TIMERS).await
}

pub async fn delete_timer(path: &str) -> Reply {
    request(path, Request::Delete).await?;
    readback(TIMERS).await
}

pub async fn put(path: &str, body: Value) -> Result<(), String> {
    request(path, Request::Put(&body)).await?;
    invalidate(path);
    if path == UPDATE {
        // A channel change cancels any approval/staged update on the server.
        invalidate("/updater/state");
    }
    Ok(())
}
/// Restore resets Valetudo settings, including the welcome preference.
/// Do not discard live map or robot state while the page is open.
pub fn invalidate_settings() {
    for path in [
        INFO,
        VERSION,
        AUTH,
        MQTT,
        NTP,
        NETWORK,
        NAME,
        UPDATE,
        CAMERA,
        CAMERA_PROPS,
        "/networkadvertisement/properties",
        "/mqtt/properties",
        "/mqtt/status",
        "/ntpclient/status",
        "/updater/state",
        "/valetudo/log/level",
        TIMERS,
    ] {
        invalidate(path);
    }
}
pub fn invalidate(path: &str) {
    CACHE.with_borrow_mut(|c| {
        if let Some(q) = c.get_mut(path) {
            q.generation += 1;
            q.updated = f64::NEG_INFINITY;
            q.pending = None;
            q.data = None;
        }
    })
}
pub async fn save(path: &str, body: Value) -> Reply {
    put(path, body).await?;
    match path {
        UPDATE | NAME => readback(path).await,
        _ => refresh(path).await,
    }
}

struct Connection {
    source: EventSource,
    _message: EventListener,
    _error: EventListener,
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.source.close()
    }
}
#[derive(Default)]
struct Subscription {
    connection: Option<Connection>,
    retry: Option<Timeout>,
    cleanup: Option<Timeout>,
    last_id: String,
}

/// Each mounted view declares its streams. Reuse the cache writer across rapid navigations.
pub fn subscribe(active: &[Stream]) {
    STREAMS.with_borrow_mut(|streams| {
        for (&kind, sub) in streams.iter_mut() {
            if active.contains(&kind) {
                sub.cleanup = None
            } else if sub.cleanup.is_none() {
                sub.cleanup = Some(Timeout::new(500, move || {
                    STREAMS.with_borrow_mut(|s| {
                        s.remove(&kind);
                    })
                }));
            }
        }
        for &kind in active {
            streams.entry(kind).or_insert_with(|| {
                let mut sub = Subscription::default();
                connect(kind, &mut sub);
                sub
            });
        }
    });
}
fn reconnect(kind: Stream) -> Timeout {
    Timeout::new(
        (js_sys::Math::random() * 30000.).round() as u32,
        move || {
            STREAMS.with_borrow_mut(|streams| {
                if let Some(sub) = streams.get_mut(&kind) {
                    connect(kind, sub)
                }
            });
        },
    )
}
fn connect(kind: Stream, sub: &mut Subscription) {
    let mut url = format!("./api/v2{}/sse", kind.path());
    if !sub.last_id.is_empty() {
        url.push_str("?lastEventId=");
        url.push_str(&String::from(js_sys::encode_uri_component(&sub.last_id)));
    }
    let options = EventSourceInit::new();
    options.set_with_credentials(true);
    let Ok(source) = EventSource::new_with_event_source_init_dict(&url, &options) else {
        sub.retry = Some(reconnect(kind));
        return;
    };
    let message = EventListener::new(&source, kind.event(), move |event| {
        let Some(event) = event.dyn_ref::<MessageEvent>() else {
            return;
        };
        let Some(text) = event.data().as_string() else {
            return;
        };
        STREAMS.with_borrow_mut(|s| {
            if let Some(sub) = s.get_mut(&kind) {
                sub.last_id = event.last_event_id()
            }
        });
        if kind == Stream::Log {
            let (value, truncated) = CACHE.with_borrow_mut(|c| {
                let q = c.entry(kind.path().to_owned()).or_default();
                let mut value = q.data.take().unwrap_or_default();
                let truncated = crate::shell::append_log(Rc::make_mut(&mut value), &text);
                if q.pending.is_some()
                    && q.log_events.len() < 2048
                    && q.log_bytes + text.len() <= crate::shell::LOG_BYTES
                {
                    q.log_bytes += text.len();
                    q.log_events.push(text.clone());
                    q.data = Some(value.clone());
                } else {
                    // Supersede a slow GET once its replay queue fills. The live
                    // snapshot already includes every event still in the viewer.
                    q.log_events.clear();
                    q.log_bytes = 0;
                    q.store(value.clone());
                }
                (value, truncated)
            });
            super::live::log_view(&value, (!truncated).then_some(text.as_str()));
        } else if let Some(value) = kind.decode(None, &text) {
            let value = Rc::new(value);
            CACHE.with_borrow_mut(|c| {
                c.entry(kind.path().to_owned())
                    .or_default()
                    .store(value.clone());
            });
            super::live::update(kind, &value);
        }
    });
    let error = EventListener::new(&source, "error", move |event| {
        // CONNECTING already schedules a native reconnect with Last-Event-ID.
        if event
            .target()
            .and_then(|e| e.dyn_into::<EventSource>().ok())
            .is_some_and(|s| s.ready_state() == EventSource::CLOSED)
        {
            STREAMS.with_borrow_mut(|s| {
                if let Some(sub) = s.get_mut(&kind) {
                    sub.retry = Some(reconnect(kind))
                }
            });
        }
    });
    sub.connection = Some(Connection {
        source,
        _message: message,
        _error: error,
    });
}
