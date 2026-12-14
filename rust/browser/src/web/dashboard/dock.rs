//! Docking station controls and component health.
use super::super::{disable, set_text};
use super::{ATTRS, api, attrs, el, icon, repaint, send, set_html, status, supported, text};
use crate::controls::dock_actions;
use gloo_timers::callback::Timeout;
use serde_json::{Value, json};
use std::{cell::RefCell, fmt::Write};
use web_sys::Element;

const BUTTONS: [(&str, &str, &str); 3] = [
    ("MopDockCleanManualTrigger", "Clean", "Water"),
    ("MopDockDryManualTrigger", "Dry", "WindPower"),
    ("AutoEmptyDockManualTrigger", "Empty", "RestoreFromTrash"),
];
const COMPONENTS: [(&str, &str, &str); 4] = [
    (
        "water_tank_clean",
        "Freshwater",
        "DockComponentWaterTankClean",
    ),
    (
        "water_tank_dirty",
        "Wastewater",
        "DockComponentWaterTankDirty",
    ),
    ("detergent", "Detergent", "DockComponentDetergent"),
    ("dustbag", "Dustbag", "DockComponentDustbag"),
];

#[derive(Default)]
struct Dock {
    expanded: Option<bool>,
    components_html: String,
    executing: bool,
    feedback: Option<(String, Timeout)>,
}
thread_local! {static DOCK:RefCell<Dock>=RefCell::default();}

pub fn unmount() {
    DOCK.take();
}
pub fn supported_here() -> bool {
    BUTTONS.iter().any(|(cap, ..)| supported(cap))
}

fn dock_state(data: &Value) -> Option<&str> {
    let mut states = attrs(data, "DockStatusStateAttribute");
    let first = states.next();
    if BUTTONS[..2].iter().any(|(cap, ..)| supported(cap))
        && (first.is_none() || states.next().is_some())
    {
        return None;
    }
    Some(first.and_then(|a| a["value"].as_str()).unwrap_or("idle"))
}

fn actions(data: &Value, state: &str) -> [Option<&'static str>; 3] {
    let mop = attrs(data, "AttachmentStateAttribute")
        .find(|a| a["type"] == "mop")
        .is_some_and(|a| a["attached"] == true);
    dock_actions(status(data).0, state, mop)
}

pub fn toggle() {
    DOCK.with_borrow_mut(|d| d.expanded = d.expanded.map(|v| !v));
    repaint()
}

fn components(dock: &mut Dock, data: &Value) -> String {
    let Some(info) = api::cached("/robot") else {
        return String::new();
    };
    let Some(types) = info["modelDetails"]["supportedDockComponents"]
        .as_array()
        .filter(|a| !a.is_empty())
    else {
        return String::new();
    };
    let mut types: Vec<_> = types.iter().map(text).collect();
    types.sort_by_key(|kind| COMPONENTS.iter().position(|(key, ..)| key == kind));
    let mut tiles = String::new();
    let mut worst = 0;
    const COLORS: [&str; 4] = ["green", "purple", "yellow", "red"];
    for kind in types {
        let (_, label, image) = COMPONENTS
            .iter()
            .find(|(key, ..)| *key == kind)
            .copied()
            .unwrap_or(("", "Unknown", "Help"));
        let value = attrs(data, "DockComponentStateAttribute")
            .find(|a| a["type"] == kind)
            .map_or("", |a| text(&a["value"]));
        let (health, severity) = match value {
            "ok" => ("OK", 0),
            "empty" => ("Empty", 3),
            "full" => ("Full", 3),
            "missing" => ("Missing", 2),
            _ => ("Unknown", 1),
        };
        worst = worst.max(severity);
        let _ = write!(
            tiles,
            "<div>{}<div>{label}<strong style='color:var(--{})'>{health}</strong></div></div>",
            icon(image),
            COLORS[severity]
        );
    }
    let expanded = *dock.expanded.get_or_insert(worst != 0);
    let caption = if worst == 0 { "OK" } else { "Not OK" };
    let arrow = icon(if expanded { "ExpandLess" } else { "ExpandMore" });
    format!(
        r#"<section class="components"><button class="card-toggle" data-action="components" aria-expanded="{expanded}" aria-controls="dock-tiles">Components<strong style="color:var(--{})">{caption}</strong>{arrow}</button><div id="dock-tiles" {}>{tiles}</div></section>"#,
        COLORS[worst],
        if expanded { "" } else { "hidden" }
    )
}

fn body() -> String {
    let mut html = String::from(
        "<div class=overline id=dock-state></div><div id=dock-health></div><div class=dock-actions>",
    );
    for (cap, _, image) in BUTTONS {
        if supported(cap) {
            let _ = write!(
                html,
                r#"<button class=outlined data-action="dock-command" id="dock-{cap}" data-cap="{cap}">{}<span id="dock-label-{cap}"></span></button>"#,
                icon(image)
            );
        }
    }
    html.push_str("</div>");
    html
}

impl Dock {
    fn render(&mut self, card: &Element, data: &Value, state: &str) {
        if self.feedback.as_ref().is_some_and(|(old, _)| old != state) {
            self.feedback = None;
        }
        let pending = self.feedback.is_some();
        let _ = card.set_attribute("aria-busy", if pending { "true" } else { "false" });
        if el("dock-state").is_none() {
            set_html("dock", &body());
            self.components_html.clear();
        }
        set_text("dock-state", state);
        let health = components(self, data);
        if self.components_html != health {
            set_html("dock-health", &health);
            self.components_html = health;
        }
        for ((cap, label, _), command) in BUTTONS.into_iter().zip(actions(data, state)) {
            if !supported(cap) {
                continue;
            }
            let running = matches!((label, state), ("Clean", "cleaning") | ("Dry", "drying"));
            set_text(
                &format!("dock-label-{cap}"),
                if running { "Stop" } else { label },
            );
            let blocked =
                self.executing || command.is_none() || (pending && command != Some("trigger"));
            disable(&format!("dock-{cap}"), blocked);
        }
    }
}

pub fn update(data: &Value) {
    let Some(card) = el("dock-card") else { return };
    if let Some(state) = dock_state(data) {
        DOCK.with_borrow_mut(|d| d.render(&card, data, state));
    } else {
        set_html(
            "dock",
            "<span class=error>Error loading dock controls</span>",
        );
    }
}

pub async fn command(target: &Element) -> Result<(), String> {
    let Some(host) = el("dock") else {
        return Ok(());
    };
    let Some(data) = api::cached(ATTRS) else {
        return Ok(());
    };
    let Some(state) = dock_state(&data) else {
        return Ok(());
    };
    let cap = target.get_attribute("data-cap").unwrap_or_default();
    let Some(i) = BUTTONS
        .iter()
        .position(|(name, ..)| *name == cap && supported(name))
    else {
        return Ok(());
    };
    let Some(action) = actions(&data, state)[i] else {
        return Ok(());
    };
    let mop = action != "trigger";
    if DOCK.with_borrow(|d| d.executing || (mop && d.feedback.is_some())) {
        return Ok(());
    }
    DOCK.with_borrow_mut(|d| {
        d.executing = true;
        if mop {
            d.feedback = Some((
                state.into(),
                Timeout::new(25_000, || {
                    DOCK.with_borrow_mut(|d| d.feedback = None);
                    repaint();
                }),
            ));
        }
    });
    update(&data);
    let result = send(&cap, "", json!({"action":action}), mop).await;
    if host.is_connected() {
        DOCK.with_borrow_mut(|d| d.executing = false);
        repaint();
    }
    result
}
