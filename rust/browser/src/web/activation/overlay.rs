//! The overlay owns its animation and scheduled Web Audio buffers. Removing
//! the page or choosing Exit drops the audio context and the animation state.
use crate::{
    web::{document, el, window},
    xm::Player,
};
use gloo_timers::callback::Interval;
use js_sys::Math::random;
use serde::Deserialize;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{AudioContext, CanvasRenderingContext2d as Context, HtmlCanvasElement as Canvas};

#[derive(Deserialize)]
struct Mesh {
    v: Vec<f64>,
    e: Vec<usize>,
}
pub(super) struct Assets {
    mesh: Mesh,
    music: Vec<u8>,
}
impl Assets {
    pub(super) fn parse(data: &[u8], music: Vec<u8>) -> Result<Self, String> {
        let mesh: Mesh = serde_json::from_slice(data).map_err(|_| "Cannot read robot model")?;
        if !mesh.v.len().is_multiple_of(3)
            || !mesh.e.len().is_multiple_of(2)
            || mesh.e.iter().any(|&i| i >= mesh.v.len() / 3)
        {
            return Err("Invalid robot model".into());
        }
        Ok(Self { mesh, music })
    }
}
struct Audio {
    context: AudioContext,
    _timer: Interval,
}
impl Drop for Audio {
    fn drop(&mut self) {
        let _ = self.context.close();
    }
}
impl Audio {
    fn start(music: &[u8]) -> Option<Self> {
        let mut player = Player::load(music)?;
        let context = AudioContext::new().ok()?;
        let _ = context.resume();
        let output = context.clone();
        let mut next = 0.;
        let mut left = vec![0f32; 4096];
        let mut right = left.clone();
        let mut pump = move || -> Result<(), JsValue> {
            let now = output.current_time();
            if next < now {
                next = now
            }
            while next < now + 0.2 {
                player.mix(&mut left, &mut right);
                let buffer = output.create_buffer(2, 4096, 44100.)?;
                buffer.copy_to_channel(&left, 0)?;
                buffer.copy_to_channel(&right, 1)?;
                let node = output.create_buffer_source()?;
                node.set_buffer(Some(&buffer));
                node.connect_with_audio_node(&output.destination())?;
                node.start_with_when(next)?;
                next += buffer.duration();
            }
            Ok(())
        };
        let _timer = Interval::new(60, move || {
            let _ = pump();
        });
        Some(Self { context, _timer })
    }
}

struct Overlay {
    assets: Rc<Assets>,
    canvas: Canvas,
    ctx: Context,
    glyph: Canvas,
    letters: Context,
    audio: Option<Audio>,
    muted: bool,
    stars: Vec<[f64; 3]>,
    points: Vec<(f64, f64)>,
    scroll: f64,
    start: Option<f64>,
    last: f64,
    done: bool,
    key: String,
    changed: f64,
}
thread_local! {static CURRENT:RefCell<Option<Overlay>>=const {RefCell::new(None)};}
pub(super) fn stop() {
    CURRENT.replace(None);
    if let Some(el) = el("keygen") {
        el.remove()
    }
}
pub(super) fn mute() {
    CURRENT.with_borrow_mut(|o| {
        if let Some(scene) = o {
            scene.muted = !scene.muted;
            scene.audio = if scene.muted {
                None
            } else {
                Audio::start(&scene.assets.music)
            };
            if let Some(button) = el("mute") {
                let _ = button
                    .set_attribute("aria-pressed", if scene.muted { "true" } else { "false" });
            }
        }
    })
}
fn context(canvas: &Canvas) -> Option<Context> {
    canvas.get_context("2d").ok()??.dyn_into().ok()
}
fn viewport() -> (f64, f64) {
    let size = |v: Result<JsValue, JsValue>| v.ok().and_then(|v| v.as_f64()).unwrap_or(1.).max(1.);
    (size(window().inner_width()), size(window().inner_height()))
}
fn star(width: f64, height: f64, z: f64) -> [f64; 3] {
    [
        (random() - 0.5) * width * 1.5,
        (random() - 0.5) * height * 1.5,
        z,
    ]
}
pub(super) fn start(assets: Rc<Assets>, replay: bool) -> Result<(), String> {
    let root = document()
        .create_element("div")
        .map_err(|_| "Missing document")?;
    root.set_id("keygen");
    root.set_inner_html("<canvas id=wireframe></canvas><footer><button id=mute data-action=activation-mute aria-pressed=false>MUTE</button><button id=exit data-action=activation-exit hidden>EXIT</button></footer>");
    let canvas = root
        .query_selector("canvas")
        .ok()
        .flatten()
        .and_then(|v| v.dyn_into::<Canvas>().ok())
        .ok_or("Missing canvas")?;
    let glyph = document()
        .create_element("canvas")
        .ok()
        .and_then(|v| v.dyn_into::<Canvas>().ok())
        .ok_or("Missing glyph canvas")?;
    let letters = context(&glyph).ok_or("Canvas unavailable")?;
    let ctx = context(&canvas).ok_or("Canvas unavailable")?;
    let (width, height) = viewport();
    letters.set_font("900 24px monospace");
    glyph.set_width(
        letters
            .measure_text("A")
            .map_err(|_| "Font unavailable")?
            .width()
            .ceil() as u32,
    );
    glyph.set_height(29);
    letters.set_font("900 24px monospace");
    letters.set_text_baseline("top");
    el("page")
        .ok_or("Page closed")?
        .append_child(&root)
        .map_err(|_| "Cannot open activation")?;
    CURRENT.replace(Some(Overlay {
        audio: Audio::start(&assets.music),
        assets,
        canvas,
        ctx,
        glyph,
        letters,
        muted: false,
        stars: (0..400)
            .map(|_| star(width, height, random() * width))
            .collect(),
        points: Vec::new(),
        scroll: width,
        start: None,
        last: 0.,
        done: replay,
        key: "INITIALIZING...".into(),
        changed: 0.,
    }));
    schedule();
    Ok(())
}
fn schedule() {
    let callback = Closure::once_into_js(|now: f64| {
        let next = CURRENT.with_borrow_mut(|overlay| {
            let Some(scene) = overlay else { return false };
            if !scene.canvas.is_connected() {
                return false;
            }
            scene.draw(now);
            true
        });
        if next {
            schedule()
        }
    });
    let _ = window().request_animation_frame(callback.unchecked_ref());
}
fn key() -> String {
    const SYMBOLS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    (0..29)
        .map(|i| {
            if i % 6 == 5 {
                '-'
            } else {
                SYMBOLS[(random() * 36.) as usize] as char
            }
        })
        .collect()
}
impl Overlay {
    fn draw(&mut self, now: f64) {
        let start = *self.start.get_or_insert(now);
        let time = (now - start) / 1000.;
        let dt = (now - self.last.max(start)) / 1000.;
        self.last = now;
        let (w, h) = viewport();
        if self.canvas.width() != w as u32 || self.canvas.height() != h as u32 {
            self.canvas.set_width(w as u32);
            self.canvas.set_height(h as u32);
        }
        let ctx = &self.ctx;
        ctx.set_image_smoothing_enabled(false);
        ctx.set_fill_style_str("rgba(0,0,0,0.85)");
        ctx.fill_rect(0., 0., w, h);
        let (cx, cy) = (w / 2., h / 2.);
        let small = w < 600.;
        ctx.set_fill_style_str("white");
        for p in &mut self.stars {
            p[2] -= dt * if self.done { 900. } else { 480. };
            if p[2] <= 0. {
                *p = star(w, h, w + random() * 200.)
            }
            let k = 256. / p[2];
            let size = ((1. - p[2] / w) * 3.).max(1.);
            ctx.fill_rect(p[0] * k + cx, p[1] * k + cy, size, size);
        }
        ctx.set_line_width(2.);
        for i in (0..w as usize).step_by(10) {
            let x = i as f64;
            ctx.set_stroke_style_str(&format!("hsl({},70%,50%)", (time * 60. + x) % 360.));
            ctx.begin_path();
            for (base, phase) in [
                (50., x * 0.02 + time * 4.),
                (h - 120., x * 0.03 - time * 4.),
            ] {
                ctx.move_to(x, base);
                ctx.line_to(x, base + phase.sin() * 20.);
            }
            ctx.stroke();
        }
        let scale = ((h * 0.08).min(w * 0.12) / 24.).floor().max(2.);
        let step = self.letters.measure_text("A").map_or(14., |m| m.width()) * scale;
        for (i, ch) in "VALETUDO".chars().enumerate() {
            let i = i as f64;
            self.letters
                .clear_rect(0., 0., self.glyph.width().into(), 29.);
            self.letters
                .set_fill_style_str(&format!("hsl({},100%,50%)", (time * 120. + i * 30.) % 360.));
            let _ = self.letters.fill_text(&ch.to_string(), 0., 0.);
            let y = 100. + (time * 7. + i * 0.5).sin() * if small { 10. } else { 20. };
            for (offset, alpha) in [(scale, 0.6), (0., 1.)] {
                ctx.set_global_alpha(alpha);
                let _ = ctx.draw_image_with_html_canvas_element_and_dw_and_dh(
                    &self.glyph,
                    cx + step * (i - 4.) + offset,
                    y + offset,
                    step,
                    29. * scale,
                );
            }
        }
        ctx.set_font(&format!("{}px monospace", (w / 40.).max(14.)));
        ctx.set_text_align("left");
        ctx.set_fill_style_str("#52AEFF");
        let _ = ctx.fill_text(SCROLL, self.scroll, 130. + 36. * scale);
        self.scroll -= dt * if small { 140. } else { 210. };
        if ctx
            .measure_text(SCROLL)
            .is_ok_and(|m| self.scroll < -m.width())
        {
            self.scroll = w
        }
        let (sy, cyaw) = (time * 1.2).sin_cos();
        let (sp, cp) = (-0.5 + (time * 0.6).sin() * 0.21).sin_cos();
        self.points.clear();
        for p in self.assets.mesh.v.as_chunks::<3>().0 {
            let x = p[0] * cyaw - p[2] * sy;
            let z = p[2] * cyaw + p[0] * sy;
            let y = p[1] * cp - z * sp;
            let k = cx.min(cy) / (3.5 - z * cp - p[1] * sp).max(0.1);
            self.points
                .push((cx + x * k, cy + y * k + if small { 20. } else { 0. }));
        }
        ctx.set_line_width(1.);
        ctx.set_stroke_style_str(&format!("hsla({},100%,50%,0.8)", time * 60. % 360.));
        ctx.begin_path();
        for edge in self.assets.mesh.e.as_chunks::<2>().0 {
            let (a, b) = (self.points[edge[0]], self.points[edge[1]]);
            ctx.move_to(a.0, a.1);
            ctx.line_to(b.0, b.1);
        }
        ctx.stroke();
        ctx.set_font(&format!("{}px monospace", (w / 20.).clamp(14., 24.)));
        ctx.set_text_align("center");
        if self.done {
            if let Some(exit) = el("exit") {
                let _ = exit.remove_attribute("hidden");
            }
            if (time / 0.33).floor() % 2. == 0. {
                ctx.set_fill_style_str("#0f0");
                let _ = ctx.fill_text(">>> LICENSE PATCHED <<<", cx, h - 200.);
            }
        } else {
            if now - self.changed > 60. {
                self.key = key();
                self.changed = now
            }
            let progress = (time / 13.7).min(1.);
            let width = (w * 0.8).min(400.);
            ctx.set_fill_style_str("white");
            let _ = ctx.fill_text(&self.key, cx, h - 200.);
            ctx.set_line_width(2.);
            ctx.set_stroke_style_str("white");
            ctx.stroke_rect(cx - width / 2., h - 180., width, 15.);
            ctx.set_fill_style_str("#F7C841");
            ctx.fill_rect(cx - width / 2. + 2., h - 178., (width - 4.) * progress, 11.);
            self.done = progress >= 1.;
        }
    }
}
const SCROLL: &str = " *** PROUDLY PRESENTING >> VALETUDO << ON APRIL FIRST! +++ MORE THAN EIGHT YEARS OF CLOUD FREE VACUUM ROBOTS +++ GREETINGS TO YOU AND OTHER PEOPLE I GUESS +++ I REALLY DO NOT KNOW WHAT TO PUT HERE ... I AM JUST COPYING THIS AESTHETIC WITHOUT HAVING DEEPER TIES TO OR UNDERSTANDING OF IT!!! THIS IS ESSENTIALLY JUST POSING +++ SONG: REZ - UNREEEAL SUPERHERO 2 (CC-BY-NC-SA, APPARENTLY) ***";
