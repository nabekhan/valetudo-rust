use super::{Host, OBSTACLES, active, resize};
use crate::{
    EntityKind, Overlay, Point, View,
    editor::Mode,
    gestures::{Contact, Gesture, Phase},
    web::{api, document, el, esc, modal, supported, window},
};
use gloo_events::{EventListener, EventListenerOptions};
use gloo_timers::callback::Timeout;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Event, HtmlCanvasElement, MouseEvent, TouchEvent, WheelEvent};

pub(super) fn preference(key: &str) -> Option<String> {
    window().local_storage().ok()??.get_item(key).ok()?
}

pub(super) fn listeners(canvas: &HtmlCanvasElement) -> Vec<EventListener> {
    let mut listeners = vec![
        EventListener::new(&window(), "resize", |_| resize()),
        EventListener::new(&window(), "blur", |_| {
            active(|host| {
                if host.gesture.active() {
                    host.editor.release();
                    host.schedule();
                }
                host.gesture = Gesture::Idle;
                host.resume();
            })
        }),
        EventListener::new(&document(), "visibilitychange", |_| active(Host::resume)),
        EventListener::new_with_options(
            canvas,
            "wheel",
            EventListenerOptions::enable_prevent_default(),
            |evt| {
                evt.prevent_default();
                active(|host| host.wheel(evt.unchecked_ref()));
            },
        ),
    ];
    for (name, phase) in [
        ("mousedown", Phase::Start),
        ("touchstart", Phase::Start),
        ("mousemove", Phase::Move),
        ("touchmove", Phase::Move),
        ("mouseup", Phase::End),
        ("mouseleave", Phase::End),
        ("mouseout", Phase::End),
        ("touchend", Phase::End),
        ("touchcancel", Phase::End),
    ] {
        listeners.push(EventListener::new_with_options(
            canvas,
            name,
            EventListenerOptions::enable_prevent_default(),
            move |evt| {
                evt.prevent_default();
                evt.stop_propagation();
                active(|host| host.contact(evt, phase));
            },
        ));
    }
    listeners
}

// web-sys exposes these legacy IDL coordinates as integers. Preserve
// fractional CSS positions until the HiDPI conversion rounds them.
fn coordinates(event: &JsValue, x: &str, y: &str) -> Option<Point> {
    let read = |key: &str| {
        js_sys::Reflect::get(event, &key.into())
            .ok()?
            .as_f64()
            .filter(|n| n.is_finite())
    };
    Some(Point::new(read(x)?, read(y)?))
}

impl Host {
    fn wheel(&mut self, evt: &WheelEvent) {
        let Some(view) = self.transform else {
            return;
        };
        let Some(offset) = coordinates(evt, "offsetX", "offsetY") else {
            return;
        };
        if let Some(next) = view.wheel(offset, evt.delta_y(), self.dpi) {
            self.transform = Some(next);
            self.schedule();
            self.scroll = Some(Timeout::new(250, || {
                active(|host| {
                    host.scroll = None;
                    host.resume();
                })
            }));
        }
    }

    fn contact(&mut self, evt: &Event, phase: Phase) {
        let Some(view) = &mut self.transform else {
            return;
        };
        let rect = self.canvas.get_bounding_client_rect();
        let origin = Point::new(rect.left(), rect.top());
        let before = *view;
        let was_active = self.gesture.active();
        let previous = match self.gesture {
            Gesture::Pan { last, .. } => Some(self.dpi.relative(last.client, origin)),
            _ => None,
        };
        let tap = if evt.type_().starts_with("touch") {
            let touches = evt.unchecked_ref::<TouchEvent>().changed_touches();
            let contacts: Vec<_> = (0..touches.length())
                .filter_map(|i| touches.get(i))
                .filter_map(|t| {
                    Some(Contact {
                        id: t.identifier(),
                        client: coordinates(&t, "clientX", "clientY")?,
                    })
                })
                .collect();
            self.gesture
                .handle(phase, &contacts, view, self.dpi, origin)
        } else {
            let mouse = evt.unchecked_ref::<MouseEvent>();
            if matches!(phase, Phase::Start) && mouse.button() != 0 {
                return;
            }
            let Some(client) = coordinates(mouse, "clientX", "clientY") else {
                return;
            };
            let point = Contact { id: 0, client };
            self.gesture.handle(phase, &[point], view, self.dpi, origin)
        };
        // The recognizer computes a possible viewport pan. A client that
        // consumes this motion keeps the viewport anchored instead.
        if matches!(phase, Phase::Move)
            && let (Some(last), Gesture::Pan { last: contact, .. }, Some(scene)) =
                (previous, &self.gesture, &self.scene)
            && self.editor.drag(
                before,
                self.dpi,
                last,
                self.dpi.relative(contact.client, origin),
                scene.map.data().pixel_size,
            )
        {
            *view = before;
            self.schedule();
        } else if before != *view {
            self.schedule();
        }
        if let Some(point) = tap
            && evt.type_() != "touchcancel"
        {
            self.tap(point);
        }
        if matches!(phase, Phase::End) {
            if was_active {
                self.editor.release();
                self.schedule();
            }
            self.resume();
        }
    }

    fn tap(&mut self, point: Point) {
        let Some(view) = self.transform else {
            return;
        };
        let mode = self.editor.mode;
        if (mode == Mode::Passive && crate::web::current().path != "/")
            || (self.view != View::Live && !self.allowed())
        {
            return;
        }
        if !self.editor.clients.is_empty() {
            let handled = self.editor.tap(view, self.dpi, point);
            self.schedule();
            self.render_controls();
            if handled {
                return;
            }
        }
        let Some(scene) = &self.scene else { return };
        if self.view == View::Live
            && let Some(markers) = &self.markers
        {
            for overlay in scene.map.overlays(self.view) {
                if let Overlay::Entity {
                    kind: EntityKind::Obstacle,
                    points,
                    metadata,
                } = overlay
                    && self.dpi.obstacle_hit(
                        view.apply(points[0]),
                        markers.obstacle_width(),
                        view.tracked_scale().x,
                        point,
                    )
                {
                    self.image_error = obstacle(
                        metadata.label.as_deref().unwrap_or_default(),
                        metadata.id.as_deref(),
                    );
                    return;
                }
            }
        }
        match mode {
            Mode::GoTo => {
                self.editor.target = view.inverse().map(|inv| inv.apply(point));
                self.render_controls();
                self.schedule();
            }
            Mode::Rooms | Mode::Segments
                if self.editor.clients.is_empty()
                    && self.selection.tap(&scene.frame, view, point, self.view) =>
            {
                self.render_controls();
                self.refresh();
            }
            _ => {}
        }
    }
}

fn obstacle(label: &str, id: Option<&str>) -> Option<EventListener> {
    let image = id.filter(|id| !id.is_empty() && supported("ObstacleImages"));
    let mut body = String::new();
    if image.is_some() {
        body.push_str(r#"<img id="obstacle-photo" alt="Obstacle">"#);
    }
    body.push_str(&esc(label));
    modal(
        "Obstacle Information",
        &body,
        r#"<button data-action="cancel" autofocus>Close</button>"#,
    );
    let id = image?;
    let photo = el("obstacle-photo")?;
    let properties = api::cached(OBSTACLES);
    let dimension = |name: &str, default: u64| {
        properties
            .as_ref()
            .and_then(|p| p["dimensions"][name].as_u64())
            .unwrap_or(default)
    };
    let width = dimension("width", 320);
    let height = dimension("height", 240);
    let _ = photo.set_attribute("width", &width.to_string());
    let _ = photo.set_attribute("height", &height.to_string());
    let target = photo.clone();
    let listener = EventListener::once(&photo, "error", move |_| {
        let w = width as f64 / 4.;
        let h = height as f64 / 4.;
        let x = (56. - w) / 2.;
        let y = (50. - h) / 2.;
        let paths = include_str!("obstacle-fallback.svg.inc");
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" shape-rendering="crispEdges" width="{width}" height="{height}" viewBox="{x} {y} {w} {h}">{paths}</svg>"#
        );
        let _ = target.set_attribute(
            "src",
            &format!(
                "data:image/svg+xml,{}",
                String::from(js_sys::encode_uri_component(&svg))
            ),
        );
    });
    let key = String::from(js_sys::encode_uri_component(id));
    let _ = photo.set_attribute(
        "src",
        &format!("./api/v2/robot/capabilities/ObstacleImagesCapability/img/{key}"),
    );
    Some(listener)
}
