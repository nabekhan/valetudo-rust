//! Discrete sliders. A drag only previews a value. A committed change
//! waits for an attribute update and rolls back after five seconds.
use super::super::{esc, input, set_text, toast};
use super::{ATTRS, LOADING, api, attrs, el, icon, send, set_html, supported};
use crate::controls::{friendly, presets};
use gloo_timers::callback::Timeout;
use serde_json::{Value, json};
use std::{cell::RefCell, fmt::Write};
use wasm_bindgen_futures::spawn_local;
use web_sys::Element;

struct Setting {
    cap: &'static str,
    kind: &'static str,
    label: &'static str,
    image: &'static str,
}
const SETTINGS: [Setting; 3] = [
    Setting {
        cap: "OperationModeControl",
        kind: "operation_mode",
        label: "Mode",
        image: "AppRegistration",
    },
    Setting {
        cap: "FanSpeedControl",
        kind: "fan_speed",
        label: "Fan",
        image: "FanSpeedMedium",
    },
    Setting {
        cap: "WaterUsageControl",
        kind: "water_grade",
        label: "Water",
        image: "WaterGradeLow",
    },
];

#[derive(Default)]
struct Slider {
    adopted: usize,
    reset: Option<Timeout>,
    requests: usize,
    failed: bool,
}
thread_local! {static SLIDERS:RefCell<[Slider;3]>=RefCell::default();}
pub fn unmount() {
    SLIDERS.take();
}

impl Setting {
    fn path(&self) -> String {
        format!("/robot/capabilities/{}Capability/presets", self.cap)
    }
    fn value<'a>(&self, data: &'a Value) -> Option<&'a str> {
        attrs(data, "PresetSelectionStateAttribute")
            .find(|a| a["type"] == self.kind)?
            .get("value")?
            .as_str()
    }
    fn mark(&self, name: &str) -> String {
        let label = friendly(name);
        let symbol = match (self.kind, name) {
            ("operation_mode", "vacuum") => "OperationModeVacuum".into(),
            ("operation_mode", "mop") => "OperationModeMop".into(),
            ("operation_mode", "vacuum_and_mop") => "OperationModeVacuumAndMop".into(),
            ("operation_mode", "vacuum_then_mop") => "OperationModeVacuumThenMop".into(),
            ("fan_speed", "off" | "min" | "low" | "medium" | "high" | "max" | "turbo") => {
                format!("FanSpeed{label}")
            }
            ("water_grade", "off" | "min" | "low" | "medium" | "high" | "max") => {
                format!("WaterGrade{label}")
            }
            _ => return esc(label),
        };
        icon(&symbol)
    }
    fn render(&self, values: &[&str]) -> String {
        let mut marks = String::new();
        let last = values.len() - 1;
        for (index, name) in values.iter().enumerate() {
            let label = esc(friendly(name));
            let pos = position(index, last);
            let wide = if matches!(*name, "vacuum_and_mop" | "vacuum_then_mop") {
                "wide"
            } else {
                ""
            };
            let _ = write!(
                marks,
                r#"<button class="mark {wide}" style="left:{pos}%" data-action="preset-mark" data-setting="{}" data-index="{index}" title="{label}" aria-label="{label}">{}</button>"#,
                self.kind,
                self.mark(name)
            );
        }
        let kind = self.kind;
        let disabled = if last == 0 { "disabled" } else { "" };
        format!(
            r#"<div class="scale"><input type="range" min="0" max="{last}" step="1" id="{kind}" data-setting="{kind}" aria-labelledby="{}Capability-slider-label" {disabled}>{marks}</div>"#,
            self.cap
        )
    }
}

fn position(index: usize, last: usize) -> f64 {
    100. * index as f64 / last.max(1) as f64
}

pub fn html() -> String {
    let mut html = String::new();
    for setting in SETTINGS.iter().filter(|s| supported(s.cap)) {
        let kind = setting.kind;
        let _ = write!(
            html,
            r#"<section id="{kind}-card" class="control-card preset">
          <button class="card-toggle" data-action="preset-toggle" data-setting="{kind}" aria-controls="{kind}-body" aria-expanded="false">{}<span id="{}Capability-slider-label">{}</span>
          <span class="spinner"></span><span id="{kind}-label" class="preset-value"></span>{}{}</button>
          <div id="{kind}-body" class="preset-body" hidden>{LOADING}</div></section>"#,
            icon(setting.image),
            setting.cap,
            setting.label,
            icon("ExpandMore"),
            icon("ExpandLess")
        );
    }
    html
}

pub fn mount() {
    for (i, setting) in SETTINGS
        .iter()
        .enumerate()
        .filter(|(_, s)| supported(s.cap))
    {
        spawn_local(async move {
            let Some(host) = el(&format!("{}-card", setting.kind)) else {
                return;
            };
            let result = api::get(&setting.path()).await;
            if host.is_connected() {
                SLIDERS.with_borrow_mut(|s| s[i].failed = result.is_err());
                refresh(i);
            }
        });
    }
}

fn refresh(i: usize) {
    let data = api::cached(ATTRS);
    update_one(i, data.as_deref().unwrap_or(&Value::Null));
}

pub fn update(data: &Value) {
    for (i, setting) in SETTINGS.iter().enumerate() {
        if supported(setting.cap) {
            update_one(i, data)
        }
    }
}

fn update_one(i: usize, data: &Value) {
    let setting = &SETTINGS[i];
    let kind = setting.kind;
    let Some(card) = el(&format!("{kind}-card")) else {
        return;
    };
    let current = setting.value(data);
    let list = api::cached(&setting.path());
    let values = list.as_deref().map(presets).unwrap_or_default();
    let index = current
        .and_then(|current| values.iter().position(|&v| v == current))
        .unwrap_or_default();
    let (pending, preview, failed) = SLIDERS.with_borrow_mut(|sliders| {
        let s = &mut sliders[i];
        if s.adopted != index {
            s.adopted = index;
            s.reset = None;
        }
        (
            s.requests > 0 || s.reset.is_some(),
            s.reset.is_some(),
            s.failed,
        )
    });
    let _ = card.set_attribute("aria-busy", if pending { "true" } else { "false" });
    set_text(
        &format!("{kind}-label"),
        if pending {
            ""
        } else {
            current.map_or("", friendly)
        },
    );
    if list.is_none() && !failed {
        return;
    }
    let body = format!("{kind}-body");
    if current.is_none() || values.is_empty() || failed {
        set_html(
            &body,
            &format!(
                "<span class=error>Error loading {}Capability</span>",
                setting.cap
            ),
        );
        return;
    }
    if el(kind).is_none() {
        set_html(&body, &setting.render(&values));
    }
    if let Some(slider) = input(kind) {
        if !preview {
            slider.set_value(&index.to_string())
        }
        let active = slider.value().parse::<usize>().unwrap_or(index);
        if let Some(name) = values.get(active) {
            let _ = slider.set_attribute("aria-valuetext", friendly(name));
            let progress = if kind == "operation_mode" {
                0.
            } else {
                position(active, values.len() - 1)
            };
            let _ = slider.set_attribute("style", &format!("--level:{progress}%"));
        }
    }
}

fn setting_index(target: &Element) -> Option<usize> {
    let kind = target.get_attribute("data-setting")?;
    SETTINGS
        .iter()
        .position(|s| s.kind == kind && supported(s.cap))
}

pub fn toggle(target: &Element) {
    let Some(i) = setting_index(target) else {
        return;
    };
    if let Some(body) = el(&format!("{}-body", SETTINGS[i].kind)) {
        let open = body.has_attribute("hidden");
        let _ = body.toggle_attribute_with_force("hidden", !open);
        let _ = target.set_attribute("aria-expanded", if open { "true" } else { "false" });
    }
}

pub fn mark(target: &Element) {
    let Some(i) = setting_index(target) else {
        return;
    };
    if let Some(range) = input(SETTINGS[i].kind)
        && let Some(index) = target.get_attribute("data-index")
    {
        range.set_value(&index);
        slide(&range, true);
    }
}

pub fn slide(target: &Element, commit: bool) {
    let Some(i) = setting_index(target) else {
        return;
    };
    let setting = &SETTINGS[i];
    let Some(range) = input(setting.kind) else {
        return;
    };
    let Ok(index) = range.value().parse::<usize>() else {
        return;
    };
    let Some(list) = api::cached(&setting.path()) else {
        return;
    };
    let Some(&level) = presets(&list).get(index) else {
        return;
    };
    let Some(data) = api::cached(ATTRS) else {
        return;
    };
    let Some(current) = setting.value(&data) else {
        return;
    };
    let Some(card) = el(&format!("{}-card", setting.kind)) else {
        return;
    };
    let write = commit && current != level;
    SLIDERS.with_borrow_mut(|sliders| {
        let s = &mut sliders[i];
        if s.adopted != index {
            s.reset = Some(Timeout::new(5000, move || {
                SLIDERS.with_borrow_mut(|s| s[i].reset = None);
                refresh(i);
            }));
        }
        if write {
            s.requests += 1
        }
    });
    refresh(i);
    if write {
        let body = json!({"name":level});
        spawn_local(async move {
            let result = send(setting.cap, "/preset", body, true).await;
            if card.is_connected() {
                SLIDERS.with_borrow_mut(|s| s[i].requests -= 1);
                refresh(i);
            }
            if let Err(error) = result {
                toast(&error)
            }
        });
    }
}
