//! One map per route. A complete raster, hit map, path set and overlay
//! snapshot are published together. Drafts survive ordinary map updates.
mod actions;
pub(super) use actions::{action, update_controls};
mod input;
mod markers;
mod shapes;
pub(super) mod worker;

use super::{api, current, document, el, is_dark, set_text, supported, window};
use crate::{
    Dpi, Frame, Map, Overlay, Palette, Point, PreparedMap, Selection, Transform, View,
    editor::Editor, gestures::Gesture, icons::Platform, shell::Stream,
};
use futures_util::future::{AbortHandle, abortable};
use gloo_events::EventListener;
use gloo_timers::callback::Timeout;
use markers::Markers;
use serde::Deserialize;
use serde_json::Value;
use shapes::Brushes;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{Clamped, JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    CanvasRenderingContext2d as Context, HtmlCanvasElement as Canvas, HtmlImageElement, ImageData,
};

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

const SEGMENTS: &str = "/robot/capabilities/MapSegmentationCapability/properties";
const OBSTACLES: &str = "/robot/capabilities/ObstacleImagesCapability/properties";

fn active(f: impl FnOnce(&mut Host)) {
    HOST.with_borrow_mut(|slot| {
        if let Some(host) = slot
            && host.canvas.is_connected()
        {
            f(host);
        }
    });
}
pub(super) fn pending_action() -> bool {
    HOST.with_borrow(|slot| {
        slot.as_ref().is_some_and(|host| {
            current().path == "/" && (!host.selection.ids().is_empty() || host.editor.pending())
        })
    })
}
pub(super) fn status(message: &str) {
    set_text("map-error", message);
    if let Some(canvas) = el("map") {
        let _ = canvas.remove_attribute("aria-busy");
    }
}
pub(super) fn unmount() {
    HOST.take();
}
pub(super) fn refresh() {
    active(Host::refresh);
}
pub(super) fn status_ready() {
    if let Some(map) = el("map")
        && map.has_attribute("data-wait-status")
    {
        let _ = map.remove_attribute("data-wait-status");
        mount();
        refresh();
    }
}
pub(super) fn resize() {
    active(Host::resize);
}

fn context(canvas: &Canvas) -> Result<Context, JsValue> {
    canvas
        .get_context("2d")?
        .ok_or(JsValue::from_str("Canvas unavailable"))?
        .dyn_into()
        .map_err(Into::into)
}
fn offscreen(width: u32, height: u32) -> Result<Context, JsValue> {
    let layer = document().create_element("canvas")?.dyn_into::<Canvas>()?;
    layer.set_width(width);
    layer.set_height(height);
    context(&layer)
}
fn set_transform(ctx: &Context, Transform([a, b, c, d, e, f]): Transform) -> Result<(), JsValue> {
    ctx.set_transform(a, b, c, d, e, f)
}
async fn decode(src: &str) -> Result<HtmlImageElement, JsValue> {
    let image = HtmlImageElement::new()?;
    image.set_src(src);
    JsFuture::from(image.decode()).await?;
    Ok(image)
}
fn palette() -> Palette {
    if is_dark() {
        Palette::Dark
    } else {
        Palette::Light
    }
}

fn report(error: JsValue) {
    web_sys::console::error_1(&error);
    status(error.as_string().as_deref().unwrap_or("Could not draw map"));
}

fn platform() -> (Dpi, Platform) {
    let nav = window().navigator();
    let agent = nav.user_agent().unwrap_or_default().to_lowercase();
    let apple = ["iphone", "ipad", "ipod"].iter().any(|s| agent.contains(s));
    let safari = js_sys::Reflect::get(&nav, &"vendor".into())
        .ok()
        .and_then(|v| v.as_string())
        .as_deref()
        == Some("Apple Computer, Inc.");
    let mobile = apple
        || ["android", "webos", "blackberry", "iemobile", "opera mini"]
            .iter()
            .any(|s| agent.contains(s))
        || (nav.platform().ok().as_deref() == Some("MacIntel") && nav.max_touch_points() > 1);
    (
        if apple || safari {
            Dpi::Unscaled
        } else {
            Dpi::Device(window().device_pixel_ratio())
        },
        if mobile {
            Platform::Mobile
        } else {
            Platform::Desktop
        },
    )
}

pub(super) fn mount() {
    let Some(canvas) = el("map").and_then(|v| v.dyn_into::<Canvas>().ok()) else {
        return;
    };
    // EditMapPage and RobotCoverageMapPage depend on both initial queries.
    // Do not register input handlers or start editing on an unknown status.
    if matches!(
        current().path.rsplit('/').next(),
        Some("segments" | "annotations" | "virtual_restrictions" | "robot_coverage")
    ) && api::cached(Stream::Attributes.path()).is_none()
    {
        let _ = canvas.set_attribute("data-wait-status", "");
        return;
    }
    let Ok(ctx) = context(&canvas) else {
        status("Canvas unavailable");
        return;
    };
    let (dpi, device) = platform();
    let view = match current().path.rsplit('/').next() {
        Some("robot_coverage") => View::Coverage,
        Some("segments") => View::Segments,
        Some("annotations") => View::Annotations,
        Some("virtual_restrictions") => View::Restrictions,
        _ => View::Live,
    };
    let watermark = super::activation::seasonal()
        && input::preference("aprilfools-valetudo-activation").is_none_or(|s| s.is_empty());
    let mut host = Host {
        ctx,
        view,
        dpi,
        mobile_sheet: super::dashboard::mobile(),
        watermark,
        canvas: canvas.clone(),
        scene: None,
        editor: Editor::new(actions::initial_mode(view)),
        panel: actions::Panel::default(),
        reload_clients: true,
        transform: None,
        gesture: Gesture::default(),
        scroll: None,
        selection: Selection::default(),
        markers: None,
        brushes: Brushes::new(dpi),
        renderer: Some(worker::Renderer::new()),
        job: None,
        pending: false,
        scheduled: false,
        _listeners: input::listeners(&canvas),
        image_error: None,
    };
    host.resize();
    host.mount_controls();
    HOST.set(Some(host));
    if current().path == "/" && supported("ObstacleImages") {
        spawn_local(async move {
            if api::get(OBSTACLES).await.is_ok() {
                active(Host::schedule);
            }
        });
    }
    spawn_local(async move {
        let result = Markers::load(device).await;
        active(|host| {
            if host.canvas == canvas {
                match result {
                    Ok(markers) => {
                        host.markers = Some(markers);
                        host.schedule();
                    }
                    Err(e) => report(e),
                }
            }
        });
    });
}

struct Scene {
    map: Rc<PreparedMap>,
    frame: Frame,
    layer: Option<Canvas>,
    paths: Vec<HtmlImageElement>,
    palette: Palette,
    selection: Selection,
}

impl Scene {
    fn status(&self) {
        status(
            if self.layer.is_none() && self.map.data().entities.is_empty() {
                "No map data"
            } else {
                ""
            },
        );
    }

    async fn build(
        raw: &Value,
        map: Rc<PreparedMap>,
        view: View,
        palette: Palette,
        selection: Selection,
        renderer: &mut worker::Renderer,
        existing_paths: Option<Vec<HtmlImageElement>>,
    ) -> Result<Self, JsValue> {
        let paths = async {
            if let Some(paths) = existing_paths {
                return Ok(paths);
            }
            let mut paths = Vec::new();
            for &style in view.path_styles() {
                if let Some(url) = map.path_data_url(palette, style) {
                    paths.push(decode(&url).await?);
                }
            }
            Ok::<_, JsValue>(paths)
        };
        // Always consume the worker response, even if SVG decoding failed.
        let (frame, paths) =
            futures_util::join!(renderer.render(raw, &map, palette, &selection), paths);
        let mut frame = frame?;
        let paths = paths?;
        let layer = if frame.rgba.is_empty() {
            None
        } else {
            let (w, h) = (frame.width as u32, frame.height as u32);
            let image = ImageData::new_with_u8_clamped_array_and_sh(Clamped(&frame.rgba), w, h)?;
            let ctx = offscreen(w, h)?;
            ctx.put_image_data(&image, 0., 0.)?;
            // Keep the lookup, release the uploaded RGBA copy.
            frame.rgba = Vec::new();
            ctx.canvas()
        };
        Ok(Self {
            map,
            frame,
            layer,
            paths,
            palette,
            selection,
        })
    }
}

struct Host {
    canvas: Canvas,
    ctx: Context,
    view: View,
    dpi: Dpi,
    mobile_sheet: bool,
    scene: Option<Scene>,
    // EditMap creates client structures once. Incoming map events must
    // not reset the geometry being edited.
    editor: Editor,
    panel: actions::Panel,
    reload_clients: bool,
    transform: Option<Transform>,
    selection: Selection,
    markers: Option<Markers>,
    brushes: Brushes,
    gesture: Gesture,
    scroll: Option<Timeout>,
    watermark: bool,
    // The renderer moves into exactly one asynchronous job at a time.
    renderer: Option<worker::Renderer>,
    job: Option<AbortHandle>,
    pending: bool,
    scheduled: bool,
    _listeners: Vec<EventListener>,
    image_error: Option<EventListener>,
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort();
        }
    }
}

impl Host {
    fn blocked(&self) -> bool {
        document().hidden() || self.gesture.active() || self.scroll.is_some()
    }

    fn refresh(&mut self) {
        if self.blocked() || self.renderer.is_none() {
            self.pending = true;
            return;
        }
        self.pending = false;
        let Some(raw) = api::cached(Stream::Map.path()) else {
            return;
        };
        if raw.is_null() {
            self.scene = None;
            self.selection.clear();
            self.editor.clear();
            self.reload_clients = true;
            self.render_controls();
            self.transform = None;
            self.schedule();
            status("No map data");
            return;
        }
        let nonce = raw["metaData"]["nonce"].as_str().unwrap_or_default();
        let theme = palette();
        let mut existing_paths = None;
        let map = if let Some(scene) = &self.scene
            && !nonce.is_empty()
            && scene.map.data().meta_data.nonce == nonce
            && scene.palette == theme
        {
            if scene.selection == self.selection {
                scene.status();
                return;
            }
            existing_paths = Some(scene.paths.clone());
            scene.map.clone()
        } else {
            // BaseMap rebuilds paths and markers from the latest props on
            // a palette change, even when movement retained the layer nonce.
            match Map::deserialize(&*raw)
                .map_err(|e| e.to_string())
                .and_then(|m| m.prepare().map_err(|e| e.to_string()))
            {
                Ok(map) => Rc::new(map),
                Err(e) => {
                    status(&e);
                    return;
                }
            }
        };
        let view = self.view;
        let mut selection = self.selection.clone();
        selection.reconcile(&map);
        let canvas = self.canvas.clone();
        let Some(mut renderer) = self.renderer.take() else {
            return;
        };
        let (job, abort) = abortable(async move {
            let result = Scene::build(
                &raw,
                map,
                view,
                theme,
                selection,
                &mut renderer,
                existing_paths,
            )
            .await;
            active(|host| {
                if host.canvas == canvas {
                    host.job = None;
                    host.renderer = Some(renderer);
                    host.complete(result);
                }
            });
        });
        self.job = Some(abort);
        spawn_local(async move {
            let _ = job.await;
        });
    }

    fn complete(&mut self, result: Result<Scene, JsValue>) {
        if self.blocked() {
            self.pending = true;
            return;
        }
        // A steady stream can outpace rendering. Commit completed frames in
        // order, then sample the newest snapshot. Newer taps take priority.
        match result {
            Ok(scene)
                if !self.pending
                    || (self.selection == scene.selection && scene.palette == palette()) =>
            {
                scene.status();
                if self.reload_clients
                    && scene.layer.is_some()
                    && self
                        .scene
                        .as_ref()
                        .is_none_or(|old| !Rc::ptr_eq(&old.map, &scene.map))
                {
                    self.editor.reload(&scene.map);
                    self.reload_clients = false;
                }
                self.selection = scene.selection.clone();
                self.scene = Some(scene);
                self.render_controls();
                self.schedule();
            }
            Ok(_) => {}
            Err(e) => report(e),
        }
        self.resume();
    }

    fn resume(&mut self) {
        if self.pending {
            self.refresh();
        }
    }

    fn resize(&mut self) {
        // HomePage replaces LiveMap when switching between the sidebar
        // and bottom sheet. Within one layout BaseMap preserves pan/zoom.
        let mobile_sheet = super::dashboard::mobile();
        if self.mobile_sheet != mobile_sheet {
            self.mobile_sheet = mobile_sheet;
            self.transform = None;
            self.gesture = Gesture::Idle;
            self.editor.release();
            self.scroll = None;
            super::live::refetch();
            super::dashboard::visible();
        }
        let width = self.canvas.client_width();
        let height = self.canvas.client_height();
        if width <= 0 || height <= 0 {
            return;
        }
        let (dpi, _) = platform();
        if self.dpi != dpi {
            self.brushes = Brushes::new(dpi);
            self.dpi = dpi;
        }
        self.canvas.set_width(dpi.pixels(width.into()) as u32);
        self.canvas.set_height(dpi.pixels(height.into()) as u32);
        self.schedule();
    }

    fn schedule(&mut self) {
        if self.scheduled {
            return;
        }
        let canvas = self.canvas.clone();
        let callback = Closure::once_into_js(move || {
            active(|host| {
                if host.canvas == canvas {
                    host.scheduled = false;
                    let needs_controls = host.transform.is_none();
                    if let Err(error) = host.draw() {
                        report(error);
                    } else if needs_controls {
                        host.render_controls();
                    }
                }
            });
        });
        self.scheduled = window()
            .request_animation_frame(callback.unchecked_ref())
            .is_ok();
    }

    fn draw(&mut self) -> Result<(), JsValue> {
        let ctx = &self.ctx;
        let size = Point::new(self.canvas.width().into(), self.canvas.height().into());
        ctx.reset_transform()?;
        ctx.clear_rect(0., 0., size.x, size.y);
        let Some(scene) = &self.scene else {
            return Ok(());
        };
        if self.canvas.client_width() == 0 || self.canvas.client_height() == 0 {
            return Ok(());
        }
        if self.transform.is_none() {
            self.transform = scene.map.fit(size);
        }
        let transform = self.transform.unwrap_or_else(|| {
            let center = scene
                .layer
                .as_ref()
                .map_or(scene.map.canvas_size() / 2., |_| {
                    Point::new(scene.frame.left.into(), scene.frame.top.into())
                });
            Transform::default().translate(size / 2. - center)
        });
        if self.transform.is_none() && scene.layer.is_some() {
            self.transform = Some(transform);
        }
        set_transform(ctx, transform)?;
        ctx.set_image_smoothing_enabled(false);
        if let Some(layer) = &scene.layer {
            ctx.draw_image_with_html_canvas_element(
                layer,
                scene.frame.left.into(),
                scene.frame.top.into(),
            )?;
        }
        for path in &scene.paths {
            ctx.draw_image_with_html_image_element(path, 0., 0.)?;
        }
        ctx.set_image_smoothing_enabled(true);
        ctx.reset_transform()?;
        let ordered = current().path == "/"
            && api::cached(SEGMENTS).is_some_and(|v| v["customOrderSupport"] == true);
        for overlay in scene.map.overlays(self.view) {
            ctx.save();
            let result = match &overlay {
                Overlay::Entity { kind, points, .. } if points.len() > 1 => {
                    self.brushes
                        .draw(ctx, transform, *kind, points, shapes::Style::Map)
                }
                _ => {
                    if let Some(markers) = &mut self.markers {
                        markers.draw(
                            ctx,
                            &overlay,
                            transform,
                            self.dpi,
                            &scene.selection,
                            ordered,
                        )
                    } else {
                        Ok(())
                    }
                }
            };
            ctx.restore();
            result?;
        }
        for client in &self.editor.clients {
            ctx.save();
            let result = self
                .brushes
                .client(ctx, transform, client, scene.map.data().pixel_size);
            ctx.restore();
            result?;
            if client.active
                && let Some(markers) = &mut self.markers
            {
                markers.handles(ctx, transform, self.dpi, client.shape)?;
            }
        }
        if let Some(target) = self.editor.target
            && let Some(markers) = &mut self.markers
        {
            markers.destination(ctx, transform, self.dpi, target)?;
        }
        if self.watermark {
            ctx.save();
            let result = watermark(ctx, size, self.dpi);
            ctx.restore();
            result?;
        }
        Ok(())
    }
}

fn watermark(ctx: &Context, size: Point, dpi: Dpi) -> Result<(), JsValue> {
    ctx.set_fill_style_str(if is_dark() {
        "rgba(255,255,255,0.3)"
    } else {
        "rgba(72,72,72,0.5)"
    });
    let title = "Activate Valetudo";
    let hint = "Go to Settings to activate Valetudo.";
    let large = r#"500 24px "Segoe UI", "IBM Plex Sans", "Helvetica", sans-serif"#;
    let small = r#"14px "Segoe UI", "IBM Plex Sans", "Helvetica", sans-serif"#;
    ctx.set_font(large);
    let width = ctx.measure_text(title)?.width();
    ctx.set_font(small);
    let x = size.x - width.max(ctx.measure_text(hint)?.width()) - 50.;
    let y = size.y - dpi.pixels(70.);
    ctx.fill_text(hint, x, y)?;
    ctx.set_font(large);
    ctx.fill_text(title, x, y - 22.)
}
