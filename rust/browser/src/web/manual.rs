//! Route-owned manual controller. Keep the latest sampled movement only
//! while waiting for a previous request to complete.
use super::{api, disable, document, el, icon, input, supported, toast, window};
use crate::controls::Vector;
use gloo_events::{EventListener, EventListenerOptions};
use gloo_timers::callback::Interval;
use serde_json::json;
use std::{cell::RefCell, fmt::Write};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, Event, KeyboardEvent, PointerEvent};

const STANDARD: &str = "/robot/capabilities/ManualControlCapability";
const HIGH: &str = "/robot/capabilities/HighResolutionManualControlCapability";
const PROPERTIES: &str = "/robot/capabilities/ManualControlCapability/properties";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Joystick,
    Dpad,
    Keyboard,
}
const MODES: [(Mode, &str, &str); 3] = [
    (Mode::Joystick, "joystick", "Joystick"),
    (Mode::Dpad, "dpad", "D-Pad"),
    (Mode::Keyboard, "keyboard", "Keyboard"),
];
const DIRECTIONS: [(&str, &str, &str); 4] = [
    ("forward", "Forward", "ArrowUpward"),
    ("rotate_left", "Rotate left", "RotateLeft"),
    ("backward", "Backward", "ArrowDownward"),
    ("rotate_right", "Rotate right", "RotateRight"),
];

struct Controller {
    path: &'static str,
    host: Element,
    mode: Mode,
    enabled: bool,
    toggling: bool,
    polling: bool,
    properties_failed: bool,
    keys: [bool; 4],
    konami: usize,
    pointer: Option<i32>,
    last_move: f64,
    vector: Vector,
    sending: bool,
    pending: Option<Vector>,
    sampler: Option<Interval>,
    _poll: Interval,
    _listeners: Vec<EventListener>,
}
thread_local! {static ACTIVE:RefCell<Option<Controller>>=const{RefCell::new(None)};}

fn with_controller(f: impl FnOnce(&mut Controller)) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(c) = slot.as_mut().filter(|c| c.host.is_connected()) {
            f(c)
        }
    });
}

pub fn unmount() {
    ACTIVE.take();
}

pub fn html() -> String {
    let mut html = String::from(r#"<section class="manual"><div id="manual-camera"></div>"#);
    if !supported("HighResolutionManualControl") && !supported("ManualControl") {
        html.push_str(
            "<div class=error>This robot does not support manual control.</div></section>",
        );
        return html;
    }
    html.push_str(r#"<div id="manual-loading" class="skeleton" role="progressbar"></div>
        <div id="manual" hidden><div id="manual-error" class="error" hidden>Error loading manual controls</div>
        <label class="check"><input id="manual-toggle" type="checkbox" role="switch">Enable manual control</label>
        <div class="mode-buttons" role="group" aria-label="Input mode">"#);
    for (_, id, label) in MODES {
        let _ = write!(
            html,
            r#"<button id="mode-{id}" data-action="input-mode" data-mode="{id}">{label}</button>"#
        );
    }
    html.push_str(r#"</div><div class="controller"><div id="joystick" data-testid="joystick-base"><button id="stick" aria-label="Joystick"></button></div><div id="dpad">"#);
    for (dir, label, image) in DIRECTIONS {
        let _ = write!(
            html,
            r#"<button class=outlined id="{dir}" data-direction="{dir}" aria-label="{label}">{}</button>"#,
            icon(image)
        );
    }
    html.push_str(r#"</div><div id="keyboard"><kbd id="key-w">W</kbd><kbd id="key-a">A</kbd><kbd id="key-s">S</kbd><kbd id="key-d">D</kbd></div></div></div></section>"#);
    html
}

pub fn mount() {
    if supported("Duststreaming") {
        spawn_local(camera())
    }
    let Some(host) = el("manual") else { return };
    let high = supported("HighResolutionManualControl");
    let path = if high { HIGH } else { STANDARD };
    let mut listeners = Vec::new();
    for event in ["keydown", "keyup"] {
        listeners.push(EventListener::new_with_options(
            &window(),
            event,
            EventListenerOptions::enable_prevent_default(),
            move |e| {
                if let Some(k) = e.dyn_ref::<KeyboardEvent>() {
                    with_controller(|c| c.key(k, event == "keydown"));
                }
            },
        ));
    }
    for event in [
        "pointerdown",
        "pointermove",
        "pointerup",
        "pointercancel",
        "lostpointercapture",
    ] {
        listeners.push(EventListener::new_with_options(
            &window(),
            event,
            EventListenerOptions::enable_prevent_default(),
            move |e| {
                if let Some(p) = e.dyn_ref::<PointerEvent>() {
                    with_controller(|c| c.pointer(p))
                }
            },
        ));
    }
    listeners.push(EventListener::new(&window(), "blur", |_| {
        with_controller(Controller::release)
    }));
    listeners.push(EventListener::new(&document(), "visibilitychange", |_| {
        if document().hidden() {
            with_controller(Controller::suspend);
        } else {
            poll(false)
        }
    }));
    ACTIVE.replace(Some(Controller {
        path,
        host,
        mode: if high { Mode::Joystick } else { Mode::Dpad },
        enabled: false,
        toggling: false,
        polling: false,
        properties_failed: false,
        keys: [false; 4],
        konami: 0,
        pointer: None,
        last_move: 0.,
        vector: Vector::default(),
        sending: false,
        pending: None,
        sampler: None,
        _poll: Interval::new(10_000, || {
            if !document().hidden() {
                poll(true)
            }
        }),
        _listeners: listeners,
    }));
    poll(false);
}

async fn camera() {
    let Some(host) = el("manual-camera") else {
        return;
    };
    let Ok(config) = api::get(api::CAMERA).await else {
        return;
    };
    if config["enabled"] != true || !host.is_connected() {
        return;
    }
    let Ok(properties) = api::get(api::CAMERA_PROPS).await else {
        return;
    };
    if !host.is_connected() {
        return;
    }
    super::video::mount(&host, &properties);
}

fn poll(force: bool) {
    with_controller(|c| {
        if c.toggling || c.polling {
            return;
        }
        c.polling = true;
        let path = c.path;
        let host = c.host.clone();
        spawn_local(async move {
            let state = async {
                if force {
                    api::refresh(path).await
                } else {
                    api::get(path).await
                }
            };
            let properties = async { path == STANDARD && api::get(PROPERTIES).await.is_err() };
            let (state, properties_failed) = futures_util::join!(state, properties);
            if !host.is_connected() {
                return;
            }
            with_controller(|c| {
                c.polling = false;
                if c.toggling {
                    return;
                }
                c.properties_failed = properties_failed;
                // A toggle may have completed while properties were loading.
                if let Some(latest) = api::cached(path) {
                    c.set_enabled(latest["enabled"] == true)
                }
                c.render(state.is_err());
            })
        });
    })
}

pub fn toggle() {
    with_controller(|c| {
        let Some(toggle) = input("manual-toggle") else {
            return;
        };
        if c.toggling {
            return;
        }
        let on = toggle.checked();
        c.toggling = true;
        c.suspend();
        toggle.set_checked(c.enabled);
        c.render(false);
        let path = c.path;
        spawn_local(async move {
            let action = if on { "enable" } else { "disable" };
            let result = api::save(path, json!({"action": action})).await;
            if !toggle.is_connected() {
                return;
            }
            with_controller(|c| {
                c.toggling = false;
                match result {
                    Ok(state) => c.set_enabled(state["enabled"] == true),
                    Err(error) => toast(&format!(
                        "An error occurred while sending command to {}:\n{error}",
                        path.rsplit('/').next().unwrap_or(path)
                    )),
                }
                c.render(false);
            })
        });
    })
}

pub fn mode(target: &Element) {
    let Some(name) = target.get_attribute("data-mode") else {
        return;
    };
    if let Some((mode, ..)) = MODES.into_iter().find(|(_, id, _)| *id == name) {
        with_controller(|c| {
            if c.mode != mode {
                c.release();
                c.konami = 0;
                c.mode = mode;
                c.render_mode();
            }
        });
    }
}

fn hide(id: &str, hidden: bool) {
    if let Some(node) = el(id) {
        let _ = node.toggle_attribute_with_force("hidden", hidden);
    }
}

impl Controller {
    fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.suspend()
        }
        self.enabled = enabled;
    }
    fn render(&self, error: bool) {
        hide("manual-loading", true);
        hide("manual", false);
        hide("manual-error", !error && !self.properties_failed);
        if let Some(toggle) = input("manual-toggle") {
            toggle.set_checked(self.enabled);
            toggle.set_disabled(self.toggling);
        }
        let disabled = !self.enabled || self.toggling;
        disable("stick", disabled);
        for (id, ..) in DIRECTIONS {
            disable(id, disabled)
        }
        self.render_mode();
    }
    fn render_mode(&self) {
        for (mode, id, _) in MODES {
            hide(id, self.mode != mode);
            if let Some(button) = el(&format!("mode-{id}")) {
                let _ = button.set_attribute(
                    "aria-pressed",
                    if self.mode == mode { "true" } else { "false" },
                );
            }
        }
    }

    fn release(&mut self) {
        self.pointer = None;
        self.keys = [false; 4];
        if let Some(stick) = el("stick") {
            let _ = stick.remove_attribute("style");
        }
        self.change(Vector::default());
    }
    fn suspend(&mut self) {
        self.sampler = None;
        self.pending = None;
        self.release();
    }
    fn change(&mut self, vector: Vector) {
        self.vector = vector;
        if self.mode == Mode::Keyboard {
            for (id, active) in [
                ("w", vector.velocity > 0.1),
                ("a", vector.angle < -10.),
                ("s", vector.velocity < -0.1),
                ("d", vector.angle > 10.),
            ] {
                if let Some(key) = el(&format!("key-{id}")) {
                    let _ = key.class_list().toggle_with_force("active", active);
                }
            }
        }
        if vector == Vector::default() {
            if self.sampler.take().is_some() {
                self.sample()
            }
        } else if self.sampler.is_none() {
            self.sample();
            self.sampler = Some(Interval::new(250, || with_controller(Controller::sample)));
        }
    }
    fn sample(&mut self) {
        if self.sending {
            self.pending = Some(self.vector);
        } else {
            self.send(self.vector)
        }
    }
    fn send(&mut self, vector: Vector) {
        let body = if self.path == HIGH {
            json!({"action":"move","vector":vector})
        } else {
            let Some(properties) = api::cached(PROPERTIES) else {
                return;
            };
            let Some(command) = vector.command(&properties["supportedMovementCommands"]) else {
                return;
            };
            json!({"action":"move","movementCommand":command})
        };
        self.sending = true;
        let path = self.path;
        let host = self.host.clone();
        spawn_local(async move {
            if !host.is_connected() {
                return;
            }
            // MovementSampler intentionally ignores individual transport errors.
            let _ = api::movement(path, body).await;
            if host.is_connected() {
                with_controller(|c| {
                    c.sending = false;
                    if let Some(next) = c.pending.take() {
                        c.send(next)
                    }
                });
            }
        });
    }

    fn pointer(&mut self, event: &PointerEvent) {
        if !self.enabled || self.toggling || document().hidden() {
            return;
        }
        let id = event.pointer_id();
        if event.type_() == "pointerdown" {
            if self.pointer.is_some() {
                return;
            }
            let Some(button) =
                event_target(event).and_then(|e| e.closest("#dpad button, #stick").ok().flatten())
            else {
                return;
            };
            if self.mode == Mode::Dpad {
                let Some(i) = DIRECTIONS.iter().position(|(key, ..)| *key == button.id()) else {
                    return;
                };
                let mut keys = [false; 4];
                keys[i] = true;
                self.change(Vector::keyboard(keys, self.path == HIGH));
            } else if self.mode != Mode::Joystick || button.id() != "stick" {
                return;
            }
            event.prevent_default();
            self.pointer = Some(id);
            let _ = button.set_pointer_capture(id);
        } else if self.pointer == Some(id) {
            if event.type_() != "pointermove" {
                self.release();
            } else if self.mode == Mode::Joystick
                && let Some(base) = el("joystick")
            {
                event.prevent_default();
                let bounds = base.get_bounding_client_rect();
                let x = f64::from(event.client_x()) - bounds.left() - 100.;
                let y = f64::from(event.client_y()) - bounds.top() - 100.;
                let vector = Vector::stick(x / 100., -y / 100.);
                if let Some(stick) = el("stick") {
                    let _ = stick.set_attribute(
                        "style",
                        &format!(
                            "transform:translate3d({}px,{}px,0)",
                            vector.angle / 1.2,
                            -vector.velocity * 100.
                        ),
                    );
                }
                let now = js_sys::Date::now();
                if now - self.last_move >= 100. {
                    self.last_move = now;
                    self.change(vector);
                }
            }
        }
    }
    fn key(&mut self, event: &KeyboardEvent, down: bool) {
        if self.mode != Mode::Keyboard || document().hidden() {
            return;
        }
        if event_target(event)
            .is_some_and(|e| matches!(e.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"))
        {
            return;
        }
        let key = event.key().to_ascii_lowercase();
        if down {
            self.konami(&key)
        }
        if !self.enabled || self.toggling {
            return;
        }
        let i = match key.as_str() {
            "w" | "arrowup" => 0,
            "a" | "arrowleft" => 1,
            "s" | "arrowdown" => 2,
            "d" | "arrowright" => 3,
            _ => return,
        };
        if down && self.keys[i] {
            return;
        }
        event.prevent_default();
        self.keys[i] = down;
        self.change(Vector::keyboard(self.keys, self.path == HIGH));
    }
    fn konami(&mut self, key: &str) {
        const SEQUENCE: [&str; 11] = [
            "arrowup",
            "arrowup",
            "arrowdown",
            "arrowdown",
            "arrowleft",
            "arrowright",
            "arrowleft",
            "arrowright",
            "b",
            "a",
            "enter",
        ];
        if key == SEQUENCE[self.konami] {
            self.konami += 1
        } else {
            self.konami = usize::from(key == SEQUENCE[0])
        }
        if self.konami == SEQUENCE.len() {
            self.konami = 0;
            if el("konami").is_none()
                && let Some(snacks) = el("snacks")
            {
                let _=snacks.insert_adjacent_html("beforeend",r#"<div id="konami">I found an easter egg and all I got was this lousy notification.<button aria-label="Close" data-action="close-konami">×</button></div>"#);
            }
        }
    }
}
fn event_target(e: &Event) -> Option<Element> {
    e.target()?.dyn_into().ok()
}
