//! The same generated Wasm module runs in a dedicated module worker. Only
//! the first request for a nonce sends the snapshot. Return the two large
//! pixel buffers as transferables. A failed worker falls back to local Rust.
use crate::{Frame, Map, Palette, PreparedMap, Selection};
use futures_channel::mpsc::{UnboundedReceiver, unbounded};
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use gloo_events::EventListener;
use gloo_timers::future::TimeoutFuture;
use js_sys::{Array, Uint8Array};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{DedicatedWorkerGlobalScope, MessageEvent, Worker, WorkerOptions, WorkerType};

#[derive(Serialize, Deserialize)]
struct Header {
    left: u32,
    top: u32,
    width: usize,
    height: usize,
    ids: Vec<String>,
}

pub(in crate::web) fn start() {
    let scope: DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let sender = scope.clone();
    let mut cached = None;
    EventListener::new(&scope, "message", move |event| {
        let evt = event.unchecked_ref::<MessageEvent>();
        if js_sys::Reflect::get(evt, &"origin".into())
            .ok()
            .and_then(|v| v.as_string())
            .is_some_and(|origin| !origin.is_empty())
        {
            return;
        }
        if let Err(error) = respond(&sender, &mut cached, &evt.data()) {
            let _ = sender.post_message(&error);
        }
    })
    .forget();
}

fn respond(
    scope: &DedicatedWorkerGlobalScope,
    cached: &mut Option<PreparedMap>,
    message: &JsValue,
) -> Result<(), JsValue> {
    let request = message.dyn_ref::<Array>().ok_or("Invalid layer request")?;
    if let Some(raw) = request.get(0).as_string() {
        let map: Map = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        *cached = Some(map.prepare().map_err(|e| e.to_string())?);
    }
    let map = cached.as_ref().ok_or("Missing worker map")?;
    let palette = if request.get(1).is_truthy() {
        Palette::Dark
    } else {
        Palette::Light
    };
    let ids: Vec<String> =
        serde_json::from_str(&request.get(2).as_string().ok_or("Missing selection")?)
            .map_err(|e| e.to_string())?;
    let Frame {
        left,
        top,
        width,
        height,
        ids,
        rgba,
        lookup,
    } = map.render(palette, &ids).map_err(|e| e.to_string())?;
    let info = serde_json::to_string(&Header {
        left,
        top,
        width,
        height,
        ids,
    })
    .map_err(|e| e.to_string())?;
    let pixels = Uint8Array::from(rgba.as_slice());
    let hits = Uint8Array::from(lookup.as_slice());
    let transfer = Array::of2(&pixels.buffer(), &hits.buffer());
    scope.post_message_with_transfer(&Array::of3(&info.into(), &pixels, &hits), &transfer)
}

struct Channel {
    worker: Worker,
    _listeners: [EventListener; 2],
    replies: UnboundedReceiver<JsValue>,
    nonce: Option<String>,
}
impl Drop for Channel {
    fn drop(&mut self) {
        self.worker.terminate();
    }
}

impl Channel {
    fn open() -> Result<Self, JsValue> {
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = Worker::new_with_options("./valetudo.js", &options)?;
        let (send, replies) = unbounded();
        let fail = send.clone();
        let message = EventListener::new(&worker, "message", move |event| {
            let _ = send.unbounded_send(event.unchecked_ref::<MessageEvent>().data());
        });
        let error = EventListener::new(&worker, "error", move |_| {
            let _ = fail.unbounded_send(JsValue::NULL);
        });
        Ok(Self {
            worker,
            _listeners: [message, error],
            replies,
            nonce: None,
        })
    }

    async fn render(
        &mut self,
        raw: &Value,
        map: &PreparedMap,
        palette: Palette,
        selection: &Selection,
    ) -> Option<Frame> {
        let nonce = &map.data().meta_data.nonce;
        let data = if !nonce.is_empty() && self.nonce.as_ref() == Some(nonce) {
            JsValue::NULL
        } else {
            raw.to_string().into()
        };
        let ids = serde_json::to_string(selection.ids()).ok()?;
        self.worker
            .post_message(&Array::of3(
                &data,
                &(palette == Palette::Dark).into(),
                &ids.into(),
            ))
            .ok()?;
        let Either::Left((Some(reply), _)) =
            select(self.replies.next(), TimeoutFuture::new(5000)).await
        else {
            return None;
        };
        let a = reply.dyn_into::<Array>().ok()?;
        let Header {
            left,
            top,
            width,
            height,
            ids,
        } = serde_json::from_str(&a.get(0).as_string()?).ok()?;
        let rgba = a.get(1).dyn_into::<Uint8Array>().ok()?.to_vec();
        let lookup = a.get(2).dyn_into::<Uint8Array>().ok()?.to_vec();
        if width.checked_mul(height)? != lookup.len() || lookup.len().checked_mul(4)? != rgba.len()
        {
            return None;
        }
        self.nonce = Some(nonce.clone());
        Some(Frame {
            left,
            top,
            width,
            height,
            ids,
            rgba,
            lookup,
        })
    }
}

/// One serial request stream per canvas. Dropping the channel terminates its worker.
pub(super) struct Renderer {
    channel: Option<Channel>,
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            channel: Channel::open().ok(),
        }
    }

    pub async fn render(
        &mut self,
        raw: &Value,
        map: &PreparedMap,
        palette: Palette,
        selection: &Selection,
    ) -> Result<Frame, JsValue> {
        if let Some(worker) = &mut self.channel {
            if let Some(frame) = worker.render(raw, map, palette, selection).await {
                return Ok(frame);
            }
            self.channel = None;
            web_sys::console::warn_1(&"Map worker unavailable, drawing locally".into());
        }
        map.render(palette, selection.ids())
            .map_err(|e| e.to_string().into())
    }
}
