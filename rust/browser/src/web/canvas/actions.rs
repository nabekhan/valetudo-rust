//! Map controls use the same selection and geometry as the displayed canvas.
mod panel;

use super::{Host, SEGMENTS, active, input::preference};
use crate::{
    Point, View,
    editor::{Action, Command, Editor, Mode, Tool},
    shell::Stream,
    web::{
        api, close, current, document, el, esc, live, modal, supported, toast_for, value, window,
    },
};
use gloo_events::EventListener;
use gloo_timers::callback::Timeout;
use serde_json::Value;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlInputElement, MouseEvent};

const MODE_KEY: &str = "live-map-mode";
const ZONES: &str = "/robot/capabilities/ZoneCleaningCapability/properties";
const MATERIALS: &str = "/robot/capabilities/MapSegmentMaterialControlCapability/properties";
const RESTRICTIONS: &str = "/robot/capabilities/CombinedVirtualRestrictionsCapability/properties";
const ANNOTATIONS: &str = "/robot/capabilities/MapAnnotationsCapability/properties";

const TOOLS: [(Tool, &str, &str); 8] = [
    (Tool::Zone, "zone", "Add"),
    (Tool::Cut, "cut", "Cutting Line"),
    (Tool::Wall, "wall", "Wall"),
    (Tool::NoGo, "no-go", "No-Go"),
    (Tool::NoMop, "no-mop", "No-Mop"),
    (Tool::Threshold, "threshold", "Threshold"),
    (Tool::Curtain, "curtain", "Curtain"),
    (Tool::Ramp, "ramp", "Ramp"),
];

pub(super) fn initial_mode(view: View) -> Mode {
    match view {
        View::Live if current().path == "/" => {
            Mode::restore(&Mode::supported(supported), preference(MODE_KEY).as_deref())
        }
        View::Segments => Mode::Segments,
        View::Restrictions => Mode::Restrictions,
        View::Annotations => Mode::Annotations,
        _ => Mode::Passive,
    }
}

fn property_path(mode: Mode) -> Option<&'static str> {
    match mode {
        Mode::Rooms => Some(SEGMENTS),
        Mode::Zones => Some(ZONES),
        Mode::Segments if supported("MapSegmentMaterialControl") => Some(MATERIALS),
        Mode::Restrictions => Some(RESTRICTIONS),
        Mode::Annotations => Some(ANNOTATIONS),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Panel {
    expanded: bool,
    busy: bool,
    generation: u32,
    failed: bool,
    html: String,
    hold: Option<(Point, Timeout)>,
    suppress_click: bool,
}

pub(in crate::web) fn update_controls() {
    active(Host::render_controls);
}

impl Host {
    pub(super) fn allowed(&self) -> bool {
        api::cached(Stream::Attributes.path()).is_some_and(|attrs| {
            let status = attrs
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| row["__class"] == "StatusStateAttribute")
                .and_then(|row| row["value"].as_str())
                .unwrap_or("error");
            self.editor.mode.allowed(status)
        })
    }

    pub(super) fn mount_controls(&mut self) {
        if self.editor.mode == Mode::Passive {
            return;
        }
        // LiveMapPage tracks custom ordering even when a different mode is restored.
        if current().path == "/" && self.editor.mode != Mode::Rooms && supported("MapSegmentation")
        {
            spawn_local(async {
                let _ = api::get(SEGMENTS).await;
            });
        }
        self.fetch_properties();
        self._listeners.extend(hold_listeners());
    }

    fn fetch_properties(&mut self) {
        self.panel.failed = false;
        let Some(path) = property_path(self.editor.mode) else {
            return;
        };
        let canvas = self.canvas.clone();
        spawn_local(async move {
            let failed = api::get(path).await.is_err();
            active(|host| {
                if host.canvas == canvas && property_path(host.editor.mode) == Some(path) {
                    host.panel.failed = failed;
                    host.render_controls();
                    host.schedule();
                }
            });
        });
    }

    fn props(&self) -> Option<Rc<Value>> {
        property_path(self.editor.mode).and_then(api::cached)
    }

    fn clear_targets(&mut self) {
        self.editor.clear();
        if !self.selection.ids().is_empty() {
            self.selection.clear();
            self.refresh();
        }
        self.schedule();
    }

    fn begin(&mut self, name: &str, target: &Element) -> Option<Command> {
        let props = self.props();
        let props = props.as_deref().unwrap_or(&Value::Null);
        let mode = self.editor.mode;
        let rename;
        let material;
        let action = match name {
            "edit-dismiss" => {
                self.panel.expanded = false;
                return None;
            }
            "edit-modes" | "edit-add" => {
                self.panel.expanded = !self.panel.expanded;
                return None;
            }
            "edit-mode" if self.view == View::Live => {
                let key = target.get_attribute("data-mode")?;
                let next = Mode::supported(supported)
                    .into_iter()
                    .find(|m| m.key() == key)?;
                self.clear_targets();
                if mode != next {
                    self.panel.generation = self.panel.generation.wrapping_add(1);
                    self.panel.busy = false;
                    self.editor = Editor::new(next);
                    self.fetch_properties();
                }
                self.panel.expanded = false;
                if let Ok(Some(storage)) = window().local_storage() {
                    let _ = storage.set_item(MODE_KEY, &key);
                }
                return None;
            }
            "edit-retry" => {
                if let Some(path) = property_path(mode) {
                    api::invalidate(path);
                }
                self.fetch_properties();
                return None;
            }
            "edit-help" => {
                crate::web::maps::help(current().path.rsplit('/').next().unwrap_or_default());
                return None;
            }
            "edit-clear" => {
                self.panel.expanded = false;
                self.clear_targets();
                return None;
            }
            "edit-refresh" => {
                self.editor.reload(&self.scene.as_ref()?.map);
                self.panel.expanded = false;
                self.schedule();
                return None;
            }
            "edit-iterations" => {
                self.editor.cycle(props);
                return None;
            }
            "edit-run" if std::mem::take(&mut self.panel.suppress_click) => return None,
            _ if self.panel.busy || (self.view != View::Live && !self.allowed()) => return None,
            "edit-run" if self.allowed() => Action::Run,
            "edit-join" => Action::Join,
            "edit-split" => Action::Split,
            "edit-save" => Action::Save,
            "edit-material" | "edit-rename" => {
                self.segment_dialog(name == "edit-rename", props);
                return None;
            }
            "edit-rename-submit" => {
                rename = value("segment-name");
                close("modal");
                Action::Rename(&rename)
            }
            "edit-material-submit" => {
                material = document()
                    .query_selector("input[name=material]:checked")
                    .ok()??
                    .dyn_into::<HtmlInputElement>()
                    .ok()?
                    .value();
                close("modal");
                Action::Material(&material)
            }
            _ => {
                let key = name.strip_prefix("edit-")?;
                let (tool, _, _) = TOOLS.iter().find(|(_, k, _)| *k == key)?;
                let size = Point::new(self.canvas.width().into(), self.canvas.height().into());
                let center = self.transform?.inverse()?.apply(size / 2.);
                if self.editor.add(*tool, center, self.selection.ids(), props) {
                    self.panel.expanded = false;
                    self.schedule();
                }
                return None;
            }
        };
        let cmd = self.editor.command(
            action,
            &self.scene.as_ref()?.map,
            self.selection.ids(),
            props,
        )?;
        if !supported(cmd.capability) {
            return None;
        }
        self.panel.expanded = false;
        self.panel.busy = true;
        Some(cmd)
    }

    fn integration_help(&mut self) {
        if !self.allowed() || self.panel.busy {
            return;
        }
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        let props = self.props();
        let Some(cmd) = self.editor.command(
            Action::Run,
            &scene.map,
            self.selection.ids(),
            props.as_deref().unwrap_or(&Value::Null),
        ) else {
            return;
        };
        let warning = if self.editor.mode == Mode::Rooms {
            ""
        } else {
            "<p>These coordinates can become invalid if the underlying map changes.</p>"
        };
        self.panel.suppress_click = true;
        modal(
            "Connect with other applications",
            &format!(
                "<p>Use this payload via MQTT or REST to trigger the selected action.</p>{warning}<pre id=map-payload>{}</pre>",
                esc(&format!("{:#}", cmd.body))
            ),
            r#"<button data-action="cancel" autofocus>OK</button>"#,
        );
    }
}

// Check the canvas identity and mode generation on return. A slow request
// from a previous route or target mode must never erase a fresh selection.
pub(in crate::web) async fn action(name: &str, target: &Element) -> Result<(), String> {
    let mut submission = None;
    active(|host| {
        if let Some(cmd) = host.begin(name, target) {
            submission = Some((host.canvas.clone(), host.panel.generation, cmd));
        }
        host.render_controls();
    });
    let Some((canvas, generation, cmd)) = submission else {
        return Ok(());
    };
    let reply = api::map_action(&cmd).await;
    active(|host| {
        if host.canvas != canvas || host.panel.generation != generation {
            return;
        }
        host.panel.busy = false;
        if reply.is_ok() {
            if matches!(host.editor.mode, Mode::Restrictions | Mode::Annotations) {
                host.reload_clients = true;
                if el("map-saved").is_none() {
                    toast_for("Saved successfully", 1000, Some("map-saved"));
                }
            } else {
                host.clear_targets();
            }
        }
        host.render_controls();
    });
    live::update(Stream::Attributes, reply?.as_ref());
    Ok(())
}

fn hold_listeners() -> Vec<EventListener> {
    let doc = document();
    let mut listeners = vec![
        EventListener::new(&doc, "pointerdown", |e| {
            let Some(event) = e.dyn_ref::<MouseEvent>() else {
                return;
            };
            let run = e
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest("[data-action=edit-run]").ok().flatten());
            active(|host| {
                host.panel.suppress_click = false;
                host.panel.hold = None;
                if event.button() == 0
                    && run.is_some_and(|button| !button.has_attribute("disabled"))
                {
                    let start = Point::new(event.client_x().into(), event.client_y().into());
                    host.panel.hold =
                        Some((start, Timeout::new(500, || active(Host::integration_help))));
                }
            });
        }),
        EventListener::new(&doc, "pointermove", |e| {
            let Some(event) = e.dyn_ref::<MouseEvent>() else {
                return;
            };
            active(|host| {
                if let Some((start, _)) = &host.panel.hold
                    && start.distance(Point::new(event.client_x().into(), event.client_y().into()))
                        > 5.
                {
                    host.panel.hold = None;
                    host.panel.suppress_click = true;
                }
            });
        }),
        EventListener::new(&doc, "keydown", |e| {
            if e.dyn_ref::<web_sys::KeyboardEvent>()
                .is_some_and(|k| k.key() == "Enter")
                && e.target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .is_some_and(|el| el.id() == "segment-name")
                && let Some(submit) =
                    el("rename-submit").and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
            {
                e.prevent_default();
                submit.click();
            }
            active(|host| {
                host.panel.suppress_click = false;
                if host.panel.expanded
                    && e.dyn_ref::<web_sys::KeyboardEvent>()
                        .is_some_and(|k| k.key() == "Escape")
                {
                    host.panel.expanded = false;
                    host.render_controls();
                }
            });
        }),
    ];
    for name in ["pointerup", "pointercancel"] {
        listeners.push(EventListener::new(&doc, name, |_| {
            active(|host| host.panel.hold = None)
        }));
    }
    listeners
}
