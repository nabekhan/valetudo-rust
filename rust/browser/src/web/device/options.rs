use super::{DND, QUIRKS, SPEAKER, VOICE, panel};
use crate::{
    device::choice,
    web::{esc, heading, icon, link, route, row, supported, text},
};
use serde_json::Value;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlSelectElement};

pub struct Setting {
    pub cap: &'static str,
    group: &'static str,
    icon: &'static str,
    pub title: &'static str,
    description: &'static str,
}

const fn setting(
    group: &'static str,
    cap: &'static str,
    icon: &'static str,
    title: &'static str,
    description: &'static str,
) -> Setting {
    Setting {
        cap,
        group,
        icon,
        title,
        description,
    }
}

pub const SETTINGS: &[Setting] = &[
    setting(
        "General",
        "KeyLock",
        "Lock",
        "Lock Keys",
        "Prevents the robot from being operated using its physical buttons.",
    ),
    setting(
        "Behavior",
        "CollisionAvoidantNavigationControl",
        "RoundaboutRight",
        "Collision-avoidant Navigation",
        "Drive a more conservative route to reduce collisions. May cause missed spots.",
    ),
    setting(
        "Behavior",
        "FloorMaterialDirectionAwareNavigationControl",
        "Explore",
        "Material-aligned Navigation",
        "Clean along the direction of the configured/detected floor material (if applicable).",
    ),
    setting(
        "Behavior",
        "CleanRouteControl",
        "Route",
        "Clean Route",
        "Trade speed for thoroughness and vice-versa.",
    ),
    setting(
        "Behavior",
        "CarpetModeControl",
        "KeyboardDoubleArrowUp",
        "Carpet Mode",
        "When enabled, the vacuum will recognize carpets automatically and increase the suction.",
    ),
    setting(
        "Behavior",
        "CarpetSensorModeControl",
        "Troubleshoot",
        "Carpet Sensor",
        "Select what action the robot should take if it detects carpet while mopping.",
    ),
    setting(
        "Behavior",
        "MopExtensionControl",
        "MopExtensionControlCapability",
        "Mop Extension",
        "Extend the mop outwards to reach closer to walls and furniture.",
    ),
    setting(
        "Behavior",
        "MopTwistControl",
        "MopTwistControlCapability",
        "Mop Twist",
        "Twist the robot to mop closer to walls and furniture. Will increase the cleanup duration.",
    ),
    setting(
        "Behavior",
        "MopExtensionFurnitureLegHandlingControl",
        "TableBar",
        "Mop Extension for Furniture Legs",
        "Use the extending mop to mop up close to legs of chairs and tables.",
    ),
    setting(
        "Perception",
        "ObstacleAvoidanceControl",
        "Cable",
        "Obstacle Avoidance",
        "Avoid obstacles using sensors such as lasers or cameras. May suffer from false positives.",
    ),
    setting(
        "Perception",
        "PetObstacleAvoidanceControl",
        "Pets",
        "Pet Obstacle Avoidance",
        "Fine-tune obstacle avoidance to avoid obstacles left by pets. Will increase the general false positive rate.",
    ),
    setting(
        "Perception",
        "ObstacleImages",
        "Photo",
        "Obstacle Images",
        "Take pictures of all encountered obstacles.",
    ),
    setting(
        "Perception",
        "CameraLightControl",
        "FlashlightOn",
        "Camera Light",
        "Illuminate the dark to improve the AI image recognition obstacle avoidance.",
    ),
    setting(
        "Dock",
        "AutoEmptyDockAutoEmptyIntervalControl",
        "AutoDelete",
        "Dock Auto-Empty",
        "Select if and/or how often the dock should auto-empty the robot.",
    ),
    setting(
        "Dock",
        "AutoEmptyDockAutoEmptyDurationControl",
        "AvTimer",
        "Auto-Empty Duration",
        "Configure the duration of the auto-empty cycle.",
    ),
    setting(
        "Dock",
        "MopDockMopWashTemperatureControl",
        "DeviceThermostat",
        "Mop Wash Temperature",
        "Select if and/or how much the dock should heat the water used to rinse the mop pads.",
    ),
    setting(
        "Dock",
        "MopDockMopAutoDryingControl",
        "Air",
        "Mop Auto-Drying",
        "Automatically dry the mop pads after a cleanup.",
    ),
    setting(
        "Dock",
        "MopDockMopDryingTimeControl",
        "AvTimer",
        "Mop Drying Time",
        "Select how long the mop should be dried with hot air after a cleanup.",
    ),
];

pub fn robot() -> String {
    let mut html = heading(
        "Robot Options",
        "Tunables and actions provided by the robot's firmware",
    );
    for (group, symbol) in [
        ("General", "Settings"),
        ("Behavior", "Schema"),
        ("Perception", "SatelliteAlt"),
        ("Dock", "Villa"),
        ("Misc", "Tune"),
    ] {
        let mut items = String::new();
        if group == "General" && supported("Locate") {
            items.push_str(&row(
                "NotListedLocation",
                "Locate Robot",
                "The robot will play a sound to announce its location",
                "<button class=outlined data-action=locate>Go</button>",
            ));
        }
        for item in SETTINGS
            .iter()
            .filter(|s| s.group == group && supported(s.cap))
        {
            items.push_str(&panel(item.cap));
        }
        if group == "Misc" {
            let mut labels = Vec::new();
            if supported(VOICE) {
                labels.push("Voice packs")
            }
            if supported(DND) {
                labels.push("Do not disturb")
            }
            if supported(SPEAKER) && supported("SpeakerTest") {
                labels.push("Speaker settings")
            }
            if !labels.is_empty() || supported(SPEAKER) || supported("SpeakerTest") {
                items.push_str(&link(route("/options/robot/system"), &labels.join(", ")));
            }
            if supported(QUIRKS) {
                items.push_str(&link(
                    route("/options/robot/quirks"),
                    "Configure firmware-specific quirks",
                ));
            }
        }
        if !items.is_empty() {
            html.push_str(&format!(
                "<h3 class=device-group>{}{group}</h3>{items}",
                icon(symbol)
            ));
        }
    }
    html
}

fn select(
    host: &Element,
    title: &str,
    current: &str,
    options: &[&str],
    label: impl Fn(&str) -> String,
) -> Result<HtmlSelectElement, String> {
    let control = host
        .query_selector("select")
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
        .ok_or("Missing selector")?;
    let _ = control.set_attribute("aria-label", title);
    control.set_disabled(options.is_empty());
    // Vendor options are opaque strings. Use DOM properties so markup,
    // punctuation and whitespace in option values survive without parsing.
    let doc = crate::web::document();
    for v in options {
        let item = doc
            .create_element("option")
            .map_err(|_| "Cannot create option")?;
        let _ = item.set_attribute("value", v);
        item.set_text_content(Some(&label(v)));
        let _ = control.append_child(&item);
    }
    control.set_value(current);
    Ok(control)
}

pub fn render(host: &Element, cap: &str, data: &Value, props: &Value) -> Result<(), String> {
    let setting = SETTINGS
        .iter()
        .find(|s| s.cap == cap)
        .ok_or("Unknown setting")?;
    let (symbol, desc) = if cap == "MopTwistControl" && supported("MopExtensionControl") {
        (
            "MopTwistControlCapabilityExtended",
            "With the mop extended, twist the robot to further reach below furniture and other overhangs.",
        )
    } else {
        (setting.icon, setting.description)
    };
    let title = setting.title;
    let mut description = desc.to_string();
    if let Some(choice) = choice(cap) {
        let options = choice.options(props);
        if options.is_empty() {
            return Err(format!("No available options for {title}"));
        }
        description.push_str(&esc(&choice.extra(props)));
        host.set_inner_html(&row(
            symbol,
            title,
            &description,
            &format!("<select data-choice={cap}></select>"),
        ));
        select(host, title, text(&data[choice.field]), &options, |v| {
            choice.label(v)
        })?;
    } else {
        let enabled = data["enabled"]
            .as_bool()
            .ok_or_else(|| format!("Invalid {title} state"))?;
        let control = format!(
            "<input type=checkbox role=switch aria-label='{title}' data-toggle={cap} {}>",
            if enabled { "checked" } else { "" }
        );
        host.set_inner_html(&row(symbol, title, &description, &control));
    }
    Ok(())
}

pub fn quirks(host: &Element, data: &Value) -> Result<(), String> {
    let mut items: Vec<_> = data
        .as_array()
        .ok_or("Error loading quirks.")?
        .iter()
        .collect();
    let locales = js_sys::Array::new();
    let options = js_sys::Object::new();
    items.sort_by(|a, b| {
        js_sys::JsString::from(text(&a["title"]))
            .locale_compare(text(&b["title"]), &locales, &options)
            .cmp(&0)
    });
    if items.is_empty() {
        host.set_inner_html("<p>No quirks. You might want to reload</p>");
        return Ok(());
    }
    host.set_inner_html("");
    for item in items {
        let id = text(&item["id"]);
        let title = text(&item["title"]);
        if id.is_empty() || title.is_empty() {
            return Err("Invalid quirk".into());
        }
        let values: Vec<_> = item["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        let card = crate::web::document()
            .create_element("section")
            .map_err(|_| "Cannot create quirk")?;
        card.set_class_name("device-card quirk");
        card.set_inner_html(&format!(
            "<h2>{}</h2><select></select><small>{}</small>",
            esc(title),
            esc(text(&item["description"]))
        ));
        let _ = host.append_child(&card);
        let control = select(&card, title, text(&item["value"]), &values, str::to_owned)?;
        let _ = control.set_attribute("data-quirk", id);
    }
    Ok(())
}
