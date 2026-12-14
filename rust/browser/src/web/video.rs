//! Shared Duststreamer player for the camera, spectator map and manual controller.
use super::{api, canvas, document, el, esc, supported, window};
use crate::video::{Frame, Stream};
use futures_util::future::{AbortHandle, abortable};
use gloo_timers::{callback::Interval, future::TimeoutFuture};
use js_sys::{Reflect, Uint8Array};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    AbortController, AbortSignal, CanvasRenderingContext2d as Context, Element,
    HtmlCanvasElement as Canvas, ImageData, ReadableStreamDefaultReader, RequestCache, RequestInit,
    Response,
};

struct Player {
    fetch: AbortController,
    task: AbortHandle,
    _timer: Interval,
}
impl Drop for Player {
    fn drop(&mut self) {
        self.task.abort();
        self.fetch.abort();
    }
}
thread_local! { static PLAYER:RefCell<Option<Player>>=const{RefCell::new(None)}; }

pub fn unmount() {
    PLAYER.take();
}

pub fn viewer() -> &'static str {
    r#"<button id="camera-viewer" aria-label="Resize camera" data-size="small" data-action="video-size" hidden></button>"#
}

pub fn cycle(host: &Element) {
    if host.has_attribute("data-lock") {
        return;
    }
    let spectator = el("map").is_some();
    if spectator
        && window()
            .match_media("(max-aspect-ratio: 3/5)")
            .ok()
            .flatten()
            .is_some_and(|q| q.matches())
    {
        return;
    }
    let size = host.get_attribute("data-size").unwrap_or_default();
    let next = match size.as_str() {
        "fullscreen" => "small",
        "small" if spectator => "medium",
        "medium" if spectator => "large",
        "large" if spectator => "xlarge",
        _ => "fullscreen",
    };
    let _ = host.set_attribute("data-size", next);
    if spectator {
        let _ = host.set_attribute("data-lock", "");
        let target = host.clone();
        gloo_timers::callback::Timeout::new(75, move || {
            let _ = target.remove_attribute("data-lock");
        })
        .forget();
    }
}

pub fn escape() {
    if let Some(host) = el("camera-viewer")
        && host.get_attribute("data-size").as_deref() == Some("fullscreen")
    {
        let _ = host.set_attribute("data-size", "small");
    }
}

fn missing_spectator_map() -> bool {
    el("map").is_some() && api::cached(crate::shell::Stream::Map.path()).is_none_or(|v| v.is_null())
}

pub fn mount_viewer() {
    let Some(host) = el("camera-viewer") else {
        return;
    };
    if !supported("Duststreaming")
        || host.has_attribute("data-loading")
        || host.first_element_child().is_some()
    {
        return;
    }
    let spectator = el("map").is_some();
    if missing_spectator_map() {
        return;
    }
    let _ = host.set_attribute("data-loading", "");
    spawn_local(async move {
        let result = load_viewer(&host).await;
        let _ = host.remove_attribute("data-loading");
        if let Err(error) = result
            && host.is_connected()
        {
            if spectator {
                super::toast(&error)
            } else if let Some(page) = el("page") {
                page.set_inner_html(&format!(
                    "<p class=error>{}</p><button data-action=retry>Retry</button>",
                    esc(&error)
                ));
            }
        }
    });
}

async fn load_viewer(host: &Element) -> Result<(), String> {
    let config = api::get(api::CAMERA).await?;
    if config["enabled"] != true || !host.is_connected() {
        return Ok(());
    }
    let properties = api::get(api::CAMERA_PROPS).await?;
    if !host.is_connected() || missing_spectator_map() {
        return Ok(());
    }
    let Some((width, height)) = dimensions(&properties) else {
        api::invalidate(api::CAMERA_PROPS);
        return Err("Invalid camera dimensions".into());
    };
    let _ = host.set_attribute(
        "style",
        &format!(
            "--aspect:{width} / {height};--split-width:{}vh",
            width as f64 * 40. / height as f64
        ),
    );
    mount(host, &properties);
    if host.first_element_child().is_none() {
        return Err("Camera canvas unavailable".into());
    }
    let _ = host.remove_attribute("hidden");
    canvas::resize();
    Ok(())
}

fn dimensions(properties: &Value) -> Option<(u32, u32)> {
    let width = properties["width"].as_u64()?;
    let height = properties["height"].as_u64()?;
    (width > 0 && height > 0 && width <= 4096 && height <= 4096 && width * height <= 4_194_304)
        .then_some((width as u32, height as u32))
}

pub fn mount(host: &Element, properties: &Value) {
    let Some((width, height)) = dimensions(properties) else {
        return;
    };
    if properties["duststreamerInstalled"] != true {
        let (w, h) = (width as f64 / 4., height as f64 / 4.);
        let (x, y) = ((56. - w) / 2., (50. - h) / 2.);
        let paths = include_str!("canvas/obstacle-fallback.svg.inc");
        host.set_inner_html(&format!(r#"<svg aria-label="Camera unavailable" shape-rendering="crispEdges" width="{width}" height="{height}" viewBox="{x} {y} {w} {h}">{paths}</svg>"#));
        return;
    }
    if let Err(e) = start(host, width, height) {
        web_sys::console::error_1(&e)
    }
}

fn start(host: &Element, width: u32, height: u32) -> Result<(), JsValue> {
    let canvas = document().create_element("canvas")?.dyn_into::<Canvas>()?;
    canvas.set_width(width);
    canvas.set_height(height);
    canvas.set_attribute("aria-label", "Camera")?;
    let context = canvas
        .get_context("2d")?
        .ok_or("Camera canvas unavailable")?
        .dyn_into::<Context>()?;
    host.append_child(&canvas)?;
    let display = Rc::new(RefCell::new(Display::new(canvas, context)));
    let fetch = AbortController::new()?;
    let signal = fetch.signal();
    let screen = Rc::clone(&display);
    let (run, task) = abortable(async move {
        loop {
            let _ = receive(&signal, &screen).await;
            screen.borrow_mut().connected = false;
            TimeoutFuture::new(3000).await;
        }
    });
    let timer = Interval::new(33, move || display.borrow_mut().tick());
    PLAYER.replace(Some(Player {
        fetch,
        task,
        _timer: timer,
    }));
    spawn_local(async move {
        let _ = run.await;
    });
    Ok(())
}

async fn receive(signal: &AbortSignal, display: &RefCell<Display>) -> Result<(), JsValue> {
    let init = RequestInit::new();
    init.set_signal(Some(signal));
    init.set_cache(RequestCache::NoStore);
    let response = JsFuture::from(window().fetch_with_str_and_init(
        "./api/v2/robot/capabilities/DuststreamingCapability/stream",
        &init,
    ))
    .await?
    .dyn_into::<Response>()?;
    if !response.ok() {
        return Err(response.status().into());
    }
    let reader: ReadableStreamDefaultReader = response
        .body()
        .ok_or("Missing camera stream")?
        .get_reader()
        .unchecked_into();
    let mut decoder = Stream::default();
    loop {
        let result = JsFuture::from(reader.read()).await?;
        if Reflect::get(&result, &"done".into())?.is_truthy() {
            return Ok(());
        }
        let chunk = Reflect::get(&result, &"value".into())?.dyn_into::<Uint8Array>()?;
        display.borrow_mut().connected = true;
        for begin in (0..chunk.length()).step_by(65536) {
            let bytes = chunk.subarray(begin, begin.saturating_add(65536)).to_vec();
            decoder.push(&bytes, |frame| display.borrow_mut().capture(frame));
        }
    }
}

struct Display {
    canvas: Canvas,
    context: Context,
    pixels: Vec<u8>,
    output: Vec<u8>,
    snow: Vec<u8>,
    random: u32,
    last_tick: f64,
    last_frame: f64,
    connected: bool,
    dirty: bool,
    noise: f64,
    saturated: Option<f64>,
    standby: bool,
    acquired: Option<f64>,
    previous: (bool, bool, bool),
}
impl Display {
    fn new(canvas: Canvas, context: Context) -> Self {
        let now = js_sys::Date::now();
        Self {
            canvas,
            context,
            pixels: vec![],
            output: vec![],
            snow: vec![],
            random: (js_sys::Math::random() * u32::MAX as f64) as u32 | 1,
            last_tick: now,
            last_frame: now,
            connected: false,
            dirty: true,
            noise: 0.,
            saturated: None,
            standby: true,
            acquired: None,
            previous: (false, false, false),
        }
    }
    fn capture(&mut self, frame: &Frame) {
        let (w, h) = (frame.width as u32, frame.height as u32);
        if self.canvas.width() != w || self.canvas.height() != h {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
        }
        frame.write_rgba(&mut self.pixels);
        self.last_frame = js_sys::Date::now();
        self.dirty = true;
    }
    fn tick(&mut self) {
        let now = js_sys::Date::now();
        let dt = (now - self.last_tick).clamp(0., 100.);
        self.last_tick = now;
        if document().hidden() {
            self.last_frame = now;
            return;
        }
        let stale = now - self.last_frame > 50.;
        self.noise = if self.standby && !stale {
            0.
        } else {
            (self.noise + if stale { dt / 1200. } else { -dt / 1200. }).clamp(0., 1.)
        };
        let noise = self.noise * self.noise * (3. - 2. * self.noise);
        if self.pixels.is_empty() {
            self.standby = true;
        } else if !self.connected && noise >= 0.98 {
            self.standby = now - *self.saturated.get_or_insert(now) >= 200.;
        } else {
            self.saturated = None;
            if noise < 0.98 {
                self.standby = false
            }
        }
        if self.standby {
            self.acquired = None
        } else if noise < 0.02 && self.acquired.is_none() {
            self.acquired = Some(now)
        }
        let elapsed = self.acquired.map_or(f64::INFINITY, |at| now - at);
        let black = elapsed < 500.;
        let label = elapsed < 2000.;
        let state = (self.standby, black, label);
        if !self.dirty && self.previous == state && (self.standby || noise <= 0.001) {
            return;
        }
        self.previous = state;
        self.dirty = false;
        let w = self.canvas.width();
        let h = self.canvas.height();
        if black {
            self.context.set_fill_style_str("black");
            self.context.fill_rect(0., 0., w.into(), h.into());
        } else {
            self.compose(w as usize, h as usize, noise);
            if let Ok(image) =
                ImageData::new_with_u8_clamped_array_and_sh(Clamped(&self.output), w, h)
            {
                let _ = self.context.put_image_data(&image, 0., 0.);
            }
        }
        if label {
            let size = (f64::from(h) * 0.06).round().max(8.);
            let margin = (size * 0.7).round();
            self.context.set_text_align("right");
            self.context.set_text_baseline("top");
            self.context.set_fill_style_str("#0ad108");
            self.context
                .set_font(&format!("bold {size}px 'VCR OSD Mono',monospace"));
            let _ = self
                .context
                .fill_text("VALETUDO", f64::from(w) - margin, margin);
        }
    }

    fn compose(&mut self, w: usize, h: usize, noise: f64) {
        const BARS: [[u8; 3]; 7] = [
            [191, 191, 191],
            [191, 191, 0],
            [0, 191, 191],
            [0, 191, 0],
            [191, 0, 191],
            [191, 0, 0],
            [0, 0, 191],
        ];
        self.output.resize(w * h * 4, 255);
        self.snow.resize(w * h, 0);
        let mut random = || {
            self.random ^= self.random << 13;
            self.random ^= self.random >> 17;
            self.random ^= self.random << 5;
            f64::from(self.random) / f64::from(u32::MAX)
        };
        for y in 0..h {
            let flicker = random();
            let mut grain = 0.;
            for x in 0..w {
                let i = y * w + x;
                let rgb = if self.standby {
                    if y >= h * 82 / 100 {
                        [if (x / (w / 8).max(1)).is_multiple_of(2) {
                            5
                        } else {
                            26
                        }; 3]
                    } else {
                        BARS[x * 7 / w]
                    }
                } else {
                    if noise > 0.001 {
                        if x % 2 == 0 {
                            grain = random().powf(0.8)
                        }
                        let sample = (grain * 0.85 + flicker * 0.15) * 255.;
                        self.snow[i] = (sample * 0.8 + f64::from(self.snow[i]) * 0.2).round() as u8;
                    }
                    std::array::from_fn(|c| {
                        let video = self.pixels[4 * i + c];
                        if noise <= 0.001 {
                            video
                        } else {
                            (f64::from(video) * (1. - noise) + f64::from(self.snow[i]) * noise)
                                .round() as u8
                        }
                    })
                };
                for (c, v) in rgb.into_iter().enumerate() {
                    self.output[4 * i + c] = if y % 2 == 0 {
                        (f64::from(v) * 0.88).round() as u8
                    } else {
                        v
                    };
                }
            }
        }
    }
}
