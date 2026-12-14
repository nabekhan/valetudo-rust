//! Broker configuration, collapsed authentication groups and topic preview.
use super::{MQTT_PROPS, checkbox, entry, number};
use crate::{
    connectivity,
    web::{api, checked, el, field, input, set_text, setup, text, value},
};
use serde_json::Value;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlTextAreaElement};
fn area(id: &str, label: &str, help: &str) -> String {
    let required = if id == "ca" { "" } else { "required" };
    format!(
        "<label>{label}<textarea id={id} rows=3 {required}></textarea><small>{help}</small></label>"
    )
}
fn area_value(id: &str) -> String {
    el(id)
        .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
        .map(|t| t.value())
        .unwrap_or_default()
}
fn section(title: &str, body: &str) -> String {
    format!("<fieldset><legend>{title}</legend><div>{body}</div></fieldset>")
}
pub(super) fn form(config: &Value, props: &Value) -> String {
    let conn = &config["connection"];
    let tls = &conn["tls"];
    let creds = &conn["authentication"]["credentials"];
    let cert = &conn["authentication"]["clientCertificate"];
    let defaults = &props["defaults"];
    let credentials = section(
        &checkbox("credentials", "Credentials", creds["enabled"] == true),
        &format!(
            "{}<small>Username for authentication</small>{}<small>Password for authentication</small>",
            entry("username", "Username", "", "required autocomplete=off"),
            setup::password("Password")
        ),
    );
    let client = section(
        &checkbox("client-cert", "Client certificate", cert["enabled"] == true),
        &format!(
            "{}{}",
            area(
                "certificate",
                "Certificate",
                "The full certificate as a multi-line string"
            ),
            area("key", "Key", "The full key as a multi-line string")
        ),
    );
    let security = section(
        &checkbox("tls", "TLS", tls["enabled"] == true),
        &format!(
            "{}{}",
            area(
                "ca",
                "CA",
                "The optional Certificate Authority to verify the connection with"
            ),
            checkbox(
                "ignore",
                "Ignore certificate errors",
                tls["ignoreCertificateErrors"] == true
            )
        ),
    );
    let connection = section(
        "Connection",
        &format!(
            "{}<small>The MQTT Broker hostname</small>{}<small>The MQTT Broker port</small>{}{}",
            entry("host", "Host", text(&conn["host"]), "required"),
            entry(
                "port",
                "Port",
                &conn["port"].to_string(),
                "type=number required"
            ),
            security,
            section("Authentication", &format!("{credentials}{client}"))
        ),
    );
    let mut body = checkbox("enabled", "MQTT enabled", config["enabled"] == true) + &connection;
    let prefix = entry(
        "prefix",
        "Topic prefix",
        text(&config["customizations"]["topicPrefix"]),
        &format!(
            "placeholder=\"{}\"",
            field(&defaults["customizations"]["topicPrefix"])
        ),
    );
    let identifier = entry(
        "identifier",
        "Identifier",
        text(&config["identity"]["identifier"]),
        &format!(
            "placeholder=\"{}\"",
            field(&defaults["identity"]["identifier"])
        ),
    );
    body.push_str(&section(
        "Customizations",
        &format!("{prefix}<small>MQTT topic prefix</small>{identifier}<small>The machine-readable name of the robot</small><p>The MQTT Topic structure will look like this:<br><code id=preview><span id=topic-preview></span>/<wbr><span id=id-preview></span>/<wbr>BatteryStateAttribute/<wbr>level</code></p>"),
    ));
    if let Some(caps) = props["optionalExposableCapabilities"]
        .as_array()
        .filter(|a| !a.is_empty())
    {
        let list = caps
            .iter()
            .enumerate()
            .map(|(i, cap)| {
                checkbox(
                    &format!("optional-{i}"),
                    &field(cap),
                    config["optionalExposedCapabilities"]
                        .as_array()
                        .is_some_and(|a| a.contains(cap)),
                )
            })
            .collect::<String>();
        body.push_str(&section("Optionally exposable capabilities", &list));
    }
    body.push_str(include_str!("../copy/mqtt.html"));
    body
}
pub(super) fn preview() {
    if let Some(props) = api::cached(MQTT_PROPS) {
        let defaults = &props["defaults"];
        let prefix = value("prefix");
        let name = value("identifier");
        for (id, value, default) in [
            (
                "topic-preview",
                connectivity::prefix(&prefix),
                &defaults["customizations"]["topicPrefix"],
            ),
            ("id-preview", &name, &defaults["identity"]["identifier"]),
        ] {
            set_text(
                id,
                if value.is_empty() {
                    text(default)
                } else {
                    value
                },
            );
        }
    }
}
pub(super) fn groups() {
    for id in ["tls", "credentials", "client-cert"] {
        if let Some(toggle) = el(id)
            && let Ok(Some(group)) = toggle.closest("fieldset")
            && let Ok(Some(content)) = group.query_selector("div")
        {
            let _ = content.toggle_attribute_with_force("hidden", !checked(id));
            let _ =
                toggle.set_attribute("aria-expanded", if checked(id) { "true" } else { "false" });
        }
    }
}
pub(super) fn optional_change(index: usize, on: bool) {
    if let Some(page) = el("page")
        && let Some(props) = api::cached(MQTT_PROPS)
        && let Some(cap) = props["optionalExposableCapabilities"].get(index)
        && let Some(mut selected) = selection()
    {
        connectivity::select_capability(&mut selected, cap, on);
        let _ = page.set_attribute("data-selected", &selected.to_string());
    }
}
fn selection() -> Option<Value> {
    el("page")?
        .get_attribute("data-selected")
        .and_then(|s| serde_json::from_str(&s).ok())
}
pub(super) fn body() -> Result<Value, String> {
    let mut cfg = api::cached(api::MQTT)
        .ok_or("Missing MQTT configuration")?
        .as_ref()
        .clone();
    cfg["enabled"] = checked("enabled").into();
    let conn = &mut cfg["connection"];
    conn["host"] = value("host").into();
    conn["port"] = number("port", 1);
    let tls = &mut conn["tls"];
    tls["enabled"] = checked("tls").into();
    tls["ignoreCertificateErrors"] = checked("ignore").into();
    let auth = &mut conn["authentication"];
    auth["credentials"]["enabled"] = checked("credentials").into();
    auth["clientCertificate"]["enabled"] = checked("client-cert").into();
    // Only replace fields the user touched. Textarea newline normalization
    // must not change an untouched certificate or CA on an unrelated edit.
    for (id, path) in [
        (
            "username",
            "/connection/authentication/credentials/username",
        ),
        (
            "password",
            "/connection/authentication/credentials/password",
        ),
        (
            "certificate",
            "/connection/authentication/clientCertificate/certificate",
        ),
        ("key", "/connection/authentication/clientCertificate/key"),
        ("ca", "/connection/tls/ca"),
    ] {
        if el(id).is_some_and(|e| e.has_attribute("data-edited")) {
            *cfg.pointer_mut(path)
                .ok_or("Invalid broker configuration")? = if input(id).is_some() {
                value(id)
            } else {
                area_value(id)
            }
            .into();
        }
    }
    cfg["customizations"]["topicPrefix"] = connectivity::prefix(&value("prefix")).into();
    cfg["identity"]["identifier"] = value("identifier").into();
    if let Some(selected) = selection() {
        cfg["optionalExposedCapabilities"] = selected
    }
    Ok(cfg)
}
pub(super) fn mount(host: &Element, data: &Value) {
    // Set private fields as DOM properties to preserve redaction tokens verbatim.
    let auth = &data["connection"]["authentication"];
    if let Some(i) = input("username") {
        i.set_value(text(&auth["credentials"]["username"]))
    }
    for (id, v) in [
        ("certificate", &auth["clientCertificate"]["certificate"]),
        ("key", &auth["clientCertificate"]["key"]),
        ("ca", &data["connection"]["tls"]["ca"]),
    ] {
        if let Some(i) = el(id).and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok()) {
            i.set_value(text(v))
        }
    }
    let _ = host.set_attribute(
        "data-selected",
        &data["optionalExposedCapabilities"].to_string(),
    );
    groups();
    preview();
}
