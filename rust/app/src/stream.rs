//! Bounded event queues. Each connection receives live changes, never an unbounded backlog.
#[cfg(feature = "simulator")]
use crate::Simulation;
use axum::{
    body::{Body, Bytes},
    http::header,
    response::{IntoResponse, Response},
};
use std::{collections::VecDeque, convert::Infallible, sync::Mutex, time::Duration};
use tokio::sync::{broadcast, oneshot};
use valetudo_drivers::live::Snapshot;
#[cfg(feature = "simulator")]
use valetudo_robot::ValetudoRobot;

pub(crate) struct Streams {
    state: Hub,
    attrs: Hub,
    map: Hub,
    log: Hub,
    logger: Option<valetudo_services::Logger>,
    history: Mutex<VecDeque<String>>,
}
impl Default for Streams {
    fn default() -> Self {
        Self {
            state: Hub::new("StateUpdated", 2),
            attrs: Hub::new("StateAttributesUpdated", 2),
            map: Hub::new("MapUpdated", 2),
            log: Hub::new("LogMessage", 16),
            logger: None,
            history: Mutex::default(),
        }
    }
}

impl Streams {
    pub(crate) fn with_logger(logger: valetudo_services::Logger) -> Self {
        Self {
            logger: Some(logger),
            ..Self::default()
        }
    }
    pub(crate) fn close(&self) {
        for hub in [&self.state, &self.attrs, &self.map, &self.log] {
            hub.clients.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }
    pub(crate) fn log(&self, text: &str) {
        self.record("info", text);
    }
    pub(crate) fn warn(&self, text: &str) {
        self.record("warn", text);
    }
    pub(crate) fn record(&self, level: &str, text: &str) {
        let mut entries = self.history.lock().unwrap_or_else(|e| e.into_inner());
        let records = self.logger.as_ref().map_or_else(
            || vec![text.to_owned()],
            |logger| logger.record(level, text),
        );
        if records.is_empty() {
            return;
        }
        // Keep a separate bounded raw history for local diagnostics and I/O failure.
        for line in text.split('\n') {
            if entries.len() >= 512 {
                entries.pop_front();
            }
            entries.push_back(line.to_owned());
        }
        for record in records {
            if self.logger.is_some() {
                if matches!(level, "warn" | "error") {
                    eprintln!("{record}");
                } else {
                    println!("{record}");
                }
            }
            if self.log.active() {
                for line in record.split('\n') {
                    self.log.send(line.replace('\r', ""));
                }
            }
        }
    }
    pub(crate) fn content(&self) -> (String, Option<std::time::SystemTime>) {
        self.logger
            .as_ref()
            .and_then(|logger| logger.snapshot().ok())
            .filter(|(s, _)| s != "\n")
            .unwrap_or_else(|| (self.history(), None))
    }
    pub(crate) fn history(&self) -> String {
        let entries = self.history.lock().unwrap_or_else(|e| e.into_inner());
        let mut text = String::new();
        for line in entries.iter() {
            text.push_str(line);
            text.push('\n');
        }
        text
    }
    pub(crate) fn subscribe(&self, path: &str) -> Option<Response> {
        let hub = match path {
            "/api/v2/robot/state/sse" => &self.state,
            "/api/v2/robot/state/attributes/sse" => &self.attrs,
            "/api/v2/robot/state/map/sse" => &self.map,
            "/api/v2/valetudo/log/content/sse" => &self.log,
            _ => return None,
        };
        Some(hub.response())
    }
    pub(crate) fn publish(&self, snapshot: &Snapshot, attrs: bool, map: bool) {
        if attrs && self.attrs.active() {
            self.attrs.send(snapshot.attributes.as_ref());
        }
        if map && self.map.active() {
            self.map.send(snapshot.map.as_ref());
        }
        if self.state.active() {
            self.state.send_state(&snapshot.attributes, &snapshot.map);
        }
    }
    #[cfg(feature = "simulator")]
    pub(crate) fn sync(&self, state: &mut Simulation) {
        let revision = state.robot.revision();
        let map_changed = revision != state.map_revision;
        state.map_revision = revision;
        let attrs = state.robot.0.attributes();
        let attrs_changed = attrs != state.previous_attrs;
        if attrs_changed {
            if self.attrs.active() {
                self.attrs.send(&attrs);
            }
            state.previous_attrs = attrs;
        }
        let send_map = map_changed && self.map.active();
        let send_state = (attrs_changed || map_changed) && self.state.active();
        if send_map || send_state {
            let map = if map_changed {
                state.robot.0.map_event()
            } else {
                state.robot.0.map()
            };
            if send_map {
                self.map.send(&map);
            }
            if send_state {
                self.state.send_state(&state.previous_attrs, &map);
            }
        }
    }
}

struct Hub {
    name: &'static str,
    tx: broadcast::Sender<Bytes>,
    clients: Mutex<Option<VecDeque<oneshot::Sender<()>>>>,
}

impl Hub {
    fn new(name: &'static str, capacity: usize) -> Self {
        Self {
            name,
            tx: broadcast::channel(capacity).0,
            clients: Mutex::new(Some(VecDeque::new())),
        }
    }
    fn active(&self) -> bool {
        self.tx.receiver_count() > 0
    }
    // Frame once. Every subscriber receives a handle to the same allocation.
    fn send(&self, text: impl std::fmt::Display) {
        let frame = format!("event: {}\ndata: {text}\n\n", self.name);
        let _ = self.tx.send(Bytes::from(frame));
    }
    fn send_state(&self, attributes: &serde_json::Value, map: &serde_json::Value) {
        // Keep the RobotState envelope in wire order. Both dynamic values
        // serialize directly into the frame without cloning the map layers.
        self.send(format_args!(
            r#"{{"__class":"RobotState","metaData":{{"version":1}},"attributes":{attributes},"map":{map}}}"#
        ));
    }
    fn response(&self) -> Response {
        let (cancel, mut stop) = oneshot::channel();
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        // An accepted HTTP request can still reach this point after close().
        let Some(clients) = clients.as_mut() else {
            return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        clients.retain(|c| !c.is_closed());
        if clients.len() >= 5
            && let Some(oldest) = clients.pop_front()
        {
            let _ = oldest.send(());
        }
        clients.push_back(cancel);
        let mut rx = self.tx.subscribe();
        let stream = async_stream::stream! {
            let mut heartbeat=tokio::time::interval(Duration::from_secs(5));
            heartbeat.tick().await;
            loop{
                let output=tokio::select!{
                    _=&mut stop=>break,
                    _=heartbeat.tick()=>Bytes::from_static(b": sse-keep-alive\n"),
                    msg=rx.recv()=>match msg{
                        Ok(frame)=>frame,
                        Err(_)=>break,
                    }
                };
                yield Ok::<_,Infallible>(output);
            }
        };
        (
            [
                (header::CONTENT_TYPE, "text/event-stream; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
                (header::HeaderName::from_static("x-accel-buffering"), "no"),
            ],
            Body::from_stream(stream),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn closed(response: Response) {
        let body =
            tokio::time::timeout(Duration::from_secs(1), to_bytes(response.into_body(), 1024))
                .await
                .expect("client should disconnect")
                .expect("valid stream");
        assert!(body.is_empty());
    }

    #[tokio::test]
    async fn full_state_frame_is_shared_and_matches_the_robot_api() {
        use http_body_util::BodyExt;
        use serde_json::json;
        let streams = Streams::default();
        let path = "/api/v2/robot/state/sse";
        let mut first = streams.subscribe(path).unwrap().into_body();
        let mut second = streams.subscribe(path).unwrap().into_body();
        let snapshot = Snapshot {
            attributes: json!([{"type":"status","value":"busy\nworking"}]).into(),
            map: json!({"layers":[{"pixels": [0,1,2]}], "name":"a \"room\""}).into(),
            revision: 7,
        };
        streams.publish(&snapshot, true, false);
        let a = first.frame().await.unwrap().unwrap().into_data().unwrap();
        let b = second.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(
            a,
            format!("event: StateUpdated\ndata: {}\n\n", snapshot.state())
        );
        assert_eq!(a.as_ptr(), b.as_ptr());
    }

    #[tokio::test]
    async fn slow_listener_cannot_hold_an_unbounded_history() {
        let hub = Hub::new("MapUpdated", 2);
        let old = hub.response();
        for _ in 0..3 {
            hub.send("changed");
        }
        closed(old).await;
        assert!(!hub.active());
    }

    #[tokio::test]
    async fn sixth_connection_evicts_the_oldest_per_hub() {
        let streams = Streams::default();
        let path = "/api/v2/robot/state/sse";
        let first = streams.subscribe(path).unwrap();
        let mut rest: Vec<_> = (0..5).map(|_| streams.subscribe(path).unwrap()).collect();
        let log = streams
            .subscribe("/api/v2/valetudo/log/content/sse")
            .unwrap();
        closed(first).await;
        assert_eq!(streams.state.tx.receiver_count(), 5);
        assert!(streams.log.active());
        streams.close();
        for response in rest.drain(..).chain([log]) {
            closed(response).await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn each_hub_sends_keepalive_after_five_seconds_and_stops_on_close() {
        use http_body_util::BodyExt;
        let streams = Streams::default();
        for path in [
            "/api/v2/robot/state/sse",
            "/api/v2/robot/state/attributes/sse",
            "/api/v2/robot/state/map/sse",
            "/api/v2/valetudo/log/content/sse",
        ] {
            let mut body = streams.subscribe(path).unwrap().into_body();
            let start = tokio::time::Instant::now();
            let data = body.frame().await.unwrap().unwrap().into_data().unwrap();
            assert_eq!(data, ": sse-keep-alive\n");
            assert_eq!(start.elapsed(), Duration::from_secs(5));
        }
        streams.close();
        assert!(!streams.map.active());
    }

    #[test]
    fn shutdown_prevents_new_long_lived_streams() {
        let streams = Streams::default();
        streams.close();
        let response = streams.subscribe("/api/v2/robot/state/sse").unwrap();
        assert_eq!(response.status(), 503);
        assert!(!streams.state.active());
    }

    #[test]
    fn log_history_discards_older_lines() {
        let streams = Streams::default();
        for _ in 0..256 {
            streams.log("first\nsecond");
        }
        streams.log("last");
        let contents = streams.history();
        assert_eq!(contents.lines().count(), 512);
        assert!(contents.starts_with("second\n"));
        assert!(contents.ends_with("last\n"));
    }
}
