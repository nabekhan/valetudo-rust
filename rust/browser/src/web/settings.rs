//! Configuration editors keep unsaved fields in the DOM. Only server replies enter the cache.
mod mqtt;
mod status;
use super::{
    api, camera, checked, close, confirm, current, dialog, disable, drawer, el, esc, heading, icon,
    input, link, modal, navigate, route, row, set_text, setup, supported, text, toast, value,
    window,
};
use crate::{connectivity, shell::friendly_name};
use gloo_events::EventListener;
use gloo_timers::future::TimeoutFuture;
use serde_json::{Value, json};
pub use status::{refresh_stale, update_status};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlSelectElement, KeyboardEvent};

const MQTT_PROPS: &str = "/mqtt/properties";
const RUNTIME: &str = "/system/runtime/info";
const DESCRIPTION: &str = "Set a custom friendly name for Network Advertisement, MQTT etc.";

fn checkbox(id: &str, label: &str, on: bool) -> String {
    format!(
        r#"<label class="check"><input type=checkbox id="{id}" {}>{label}</label>"#,
        if on { "checked" } else { "" }
    )
}
fn entry(id: &str, label: &str, val: &str, attributes: &str) -> String {
    format!(
        r#"<label>{label}<input id="{id}" value="{}" {attributes}></label>"#,
        esc(val)
    )
}
fn number(id: &str, scale: i64) -> Value {
    if el(id).is_some_and(|e| !e.has_attribute("data-edited"))
        && let Some(cfg) = endpoint().and_then(api::cached)
    {
        return if endpoint() == Some(api::MQTT) {
            cfg["connection"][id].clone()
        } else {
            cfg[id].clone()
        };
    }
    connectivity::scaled_integer(&value(id), scale)
}
fn controls() -> &'static str {
    r#"<hr><footer><button id="save" class="outlined" data-action="save" disabled>Save configuration</button></footer>"#
}
fn enable_fields() {
    let disabled = !checked("enabled");
    for id in [
        "username", "password", "server", "port", "interval", "timeout",
    ] {
        disable(id, disabled)
    }
}
pub fn endpoint() -> Option<&'static str> {
    Some(match current().path {
        "/options/connectivity/auth" => api::AUTH,
        "/options/connectivity/ntp" => api::NTP,
        "/options/connectivity/networkadvertisement" => api::NETWORK,
        "/options/connectivity/mqtt" => api::MQTT,
        "/options/connectivity/wifi" => api::WIFI,
        _ => return None,
    })
}
pub async fn render(host: &Element, path: &'static str) -> Result<(), String> {
    let page = current();
    let refresh = matches!(path, api::MQTT | api::NTP | api::WIFI);
    let mut html = format!(
        "<h2>{}{}",
        icon(page.icon),
        if path == api::AUTH {
            "HTTP Basic Auth"
        } else {
            page.title
        }
    );
    if refresh {
        html.push_str(&format!("<button class=round id=refresh-status data-action=refresh-status aria-label=Refresh>{}</button></h2><div id=connection aria-live=polite><div class=spinner></div></div><hr>",icon("Refresh")));
    } else {
        html.push_str("</h2>")
    }
    let (data, properties) = futures_util::join!(
        async {
            if path == api::WIFI {
                api::refresh(path).await
            } else {
                api::get(path).await
            }
        },
        async {
            let url = match path {
                api::MQTT => MQTT_PROPS,
                api::NETWORK => "/networkadvertisement/properties",
                api::WIFI => "/robot/capabilities/WifiConfigurationCapability/properties",
                api::NTP => status::path(path),
                _ => return Ok(std::rc::Rc::new(Value::Null)),
            };
            api::get(url).await
        }
    );
    let (data, props) = match (data, properties) {
        (Ok(data), Ok(props)) if data.is_object() && (path == api::AUTH || props.is_object()) => {
            (data, props)
        }
        _ => {
            return Err(match path {
                api::AUTH => "Error loading HTTP Basic Auth configuration",
                api::MQTT => "Error loading MQTT configuration",
                api::NETWORK => "Error loading Network Advertisement configuration",
                api::NTP => "Error loading NTP Client configuration",
                _ => "Error loading Wi-Fi Status",
            }
            .into());
        }
    };
    let mut password = None;
    match path {
        api::AUTH => {
            html.push_str(&checkbox(
                "enabled",
                "HTTP Basic Auth enabled",
                data["enabled"] == true,
            ));
            html.push_str(&format!(
                "<div class=fields>{}{}</div>",
                entry(
                    "username",
                    "Username",
                    text(&data["username"]),
                    "autocomplete=off"
                ),
                setup::password("Password")
            ));
            password = Some(text(&data["password"]));
            html.push_str("<aside>Valetudo will by default try to block access from public-routable IP addresses for your safety and convenience.<br>If you want to allow external access to your Valetudo instance, consider using a VPN such as WireGuard or OpenVPN to ensure the safety of your network.<br><br>If you don't want to use a VPN, usage of a reverse proxy in front of Valetudo and all of your other IoT and network services (e.g. Home Assistant, Jellyfin) is strongly recommended. A proper Webserver (e.g. nginx, Apache) is engineered and hardened to be public-facing. Additionally, a setup like that provides you with central access logs and the ability to implement a central auth.</aside>");
        }
        api::NETWORK => {
            html.push_str(&checkbox(
                "enabled",
                "Network Advertisement enabled",
                data["enabled"] == true,
            ));
            html.push_str(&entry(
                "hostname",
                "Zeroconf Hostname",
                text(&props["zeroconfHostname"]),
                "disabled readonly",
            ));
            html.push_str(include_str!("copy/discovery.html"));
        }
        api::NTP => {
            html.push_str(&checkbox("enabled", "NTP enabled", data["enabled"] == true));
            html.push_str("<div class=fields>");
            html.push_str(&entry("server", "Server", text(&data["server"]), ""));
            for (key, title, scale, min, max) in [
                ("port", "Port", 1, 1, 65535),
                ("interval", "Interval (hours)", 3600000, 1, 24),
                ("timeout", "Timeout (seconds)", 1000, 5, 60),
            ] {
                html.push_str(&entry(
                    key,
                    title,
                    &(data[key].as_f64().unwrap_or_default() / scale as f64).to_string(),
                    &format!("type=number min={min} max={max} required"),
                ));
            }
            html.push_str("</div>");
            html.push_str(include_str!("copy/ntp.html"));
        }
        api::MQTT => {
            html.push_str(&mqtt::form(&data, &props));
            password = Some(text(
                &data["connection"]["authentication"]["credentials"]["password"],
            ));
        }
        api::WIFI => {
            html.push_str("<h2>Change Wi-Fi configuration</h2>");
            if props["provisionedReconfigurationSupported"] == true {
                html.push_str(&setup::wifi_form("Save configuration"))
            } else {
                html.push_str(include_str!("copy/wifi.html"))
            }
        }
        _ => return Err("Unknown configuration".into()),
    }
    if path != api::WIFI {
        html.push_str(controls())
    }
    if host.is_connected() {
        host.set_inner_html(&html);
        if let Some(i) = input("username") {
            i.set_value(text(&data["username"]))
        }
        if let Some(i) = input("hostname") {
            i.set_value(text(&props["zeroconfHostname"]))
        }
        if let (Some(p), Some(s)) = (input("password"), password) {
            p.set_value(s)
        }
        if matches!(path, api::AUTH | api::NTP) {
            enable_fields()
        }
        if path == api::MQTT {
            mqtt::mount(host, &data);
        }
        if let Some(connection) = el("connection") {
            disable("refresh-status", true);
            let reply = match path {
                api::WIFI => Ok(data),
                api::NTP => Ok(props),
                _ => api::get(status::path(path)).await,
            };
            if connection.is_connected() {
                disable("refresh-status", false);
                status::draw(&connection, path, &reply)
            }
        }
    }
    Ok(())
}

pub fn edit(element: &Element) {
    let id = element.id();
    if id == "friendly" {
        if let Some(i) = input(&id) {
            i.set_value(&friendly_name(&i.value()))
        }
        return;
    }
    if el("ssid").is_some() {
        setup::validate_wifi();
        return;
    }
    if el("save").is_none() || element.closest("#page").ok().flatten().is_none() {
        return;
    }
    if id == "enabled" && matches!(endpoint(), Some(api::AUTH | api::NTP)) {
        enable_fields()
    }
    if let Some(i) = input(&id) {
        let val = i.value();
        match id.as_str() {
            "prefix" | "identifier" => {
                i.set_value(&connectivity::topic_input(&val, id == "prefix"));
                mqtt::preview();
            }
            "tls" | "credentials" | "client-cert" => mqtt::groups(),
            "host" | "server" => i.set_value(connectivity::host(&val)),
            "port" | "interval" | "timeout" => {
                let number = connectivity::scaled_integer(&val, 1);
                if number.is_number() {
                    i.set_value(&number.to_string())
                }
            }
            _ => {
                if let Some(index) = id.strip_prefix("optional-").and_then(|s| s.parse().ok()) {
                    mqtt::optional_change(index, i.checked())
                }
            }
        }
    }
    let _ = element.remove_attribute("data-submitted");
    let _ = element.set_attribute("data-edited", "");
    if let Some(save) = el("save") {
        let _ = save.set_attribute("data-dirty", "");
        if !save.has_attribute("aria-busy") {
            disable("save", false)
        }
    }
}
fn set_private_field(field: &Element, v: &str) {
    if let Some(input) = field.dyn_ref::<web_sys::HtmlInputElement>() {
        input.set_value(v)
    } else if let Some(area) = field.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        area.set_value(v)
    }
}
async fn save() -> Result<(), String> {
    let path = endpoint().ok_or("Configuration page closed")?;
    let enabled = checked("enabled");
    let body = match path {
        api::AUTH => {
            json!({"enabled":enabled,"username":value("username"),"password":value("password")})
        }
        api::NTP => {
            json!({"enabled":enabled,"server":value("server"),"port":number("port",1),"interval":number("interval",3_600_000),"timeout":number("timeout",1000)})
        }
        api::NETWORK => json!({"enabled":enabled}),
        api::MQTT => mqtt::body()?,
        _ => return Err("Unknown configuration".into()),
    };
    let host = el("page").ok_or("Page closed")?;
    let save = el("save").ok_or("Page closed")?;
    let _ = save.set_attribute("aria-busy", "true");
    let _ = save.remove_attribute("data-dirty");
    // An auth change may cause a challenge on the readback. Clear the
    // submitted secrets as soon as the PUT succeeds, even if the GET fails.
    let private: &[&str] = match path {
        api::MQTT => &["username", "password", "certificate", "key"],
        api::AUTH => &["password"],
        _ => &[],
    };
    for id in private {
        if let Some(field) = el(id) {
            let _ = field.set_attribute("data-submitted", "");
        }
    }
    let result = async {
        api::put(path, body).await?;
        if save.is_connected() {
            for id in private {
                if let Some(field) = el(id)
                    && field.has_attribute("data-submitted")
                {
                    let _ = field.remove_attribute("data-edited");
                    set_private_field(&field, "");
                }
            }
            if let Some(p) = input("password") {
                p.set_type("password");
                if let Ok(Some(button)) = host.query_selector("[data-action=visibility]") {
                    button.set_inner_html(&icon("Visibility"))
                }
            }
        }
        let data = match path {
            api::NTP | api::NETWORK => api::readback(path).await?,
            _ => api::refresh(path).await?,
        };
        if path == api::NTP {
            let status = api::readback(status::path(path)).await;
            if save.is_connected()
                && let Some(connection) = el("connection")
            {
                status::draw(&connection, path, &status);
            }
            status?;
        }
        Ok::<_, String>(data)
    }
    .await;
    let _ = save.remove_attribute("aria-busy");
    if let Err(error) = result {
        if save.is_connected() && api::cached(path).is_none() {
            host.set_inner_html("<p class=error>Could not reload configuration</p><button data-action=retry>Retry</button>");
        }
        if save.is_connected()
            && path == api::MQTT
            && !save.has_attribute("data-dirty")
            && api::cached(path).is_some()
        {
            render(&host, path).await?;
        }
        let setting = match path {
            api::NTP => "NTP Client",
            api::AUTH => "HTTP Basic Auth",
            api::NETWORK => "Network Advertisement",
            _ => "MQTT",
        };
        return Err(format!(
            "An error occurred while updating {setting} settings: {error}"
        ));
    }
    if host.is_connected() {
        if !save.has_attribute("data-dirty") {
            render(&host, path).await?;
        } else if let Some(data) = api::cached(path) {
            // A new edit while awaiting readback owns its field. Other
            // sensitive fields must take their server redaction tokens.
            for id in private {
                if let Some(field) = el(id)
                    && field.has_attribute("data-submitted")
                {
                    let auth = &data["connection"]["authentication"];
                    let stored = match *id {
                        _ if path == api::AUTH => &data[*id],
                        "username" | "password" => &auth["credentials"][*id],
                        _ => &auth["clientCertificate"][*id],
                    };
                    set_private_field(&field, text(stored));
                    let _ = field.remove_attribute("data-submitted");
                }
            }
        }
    }
    Ok(())
}
pub async fn backup(button: &Element) -> Result<(), String> {
    let info = api::cached(api::INFO).ok_or("No Valetudo information")?;
    let system = info["systemId"].as_str().unwrap_or("Valetudo");
    let (name, channel, ntp, network) = futures_util::try_join!(
        api::refresh(api::NAME),
        api::refresh(api::UPDATE),
        api::refresh(api::NTP),
        api::refresh(api::NETWORK)
    )?;
    if button.is_connected() {
        let data = crate::admin::backup(&name, &channel, &ntp, &network)
            .ok_or("Incomplete settings. Backup cancelled.")?;
        super::download::json("ValetudoSettings", system, &data)?;
    }
    Ok(())
}

pub async fn options(host: &Element) {
    let mut html = heading(
        "Valetudo Options",
        "Tunables and actions provided by Valetudo",
    );
    html.push_str(&super::activation::item());
    html.push_str(&row(
        "RestartAlt",
        "Restore Default Configuration",
        "This will only affect Valetudo",
        "<button class='error outlined' id=restore data-action=restore>Go</button>",
    ));
    html.push_str("<br>");
    html.push_str(&row("Badge","Custom Friendly Name",
        &format!("<span id=name-description>{DESCRIPTION}</span>"),
        &format!("<button class=round aria-label=Edit id=edit-name data-action=edit-name disabled>{}</button>",icon("Edit"))));
    html.push_str(&row("SystemUpdateAlt","Update Channel","Select the channel used by the inbuilt updater",
        "<select aria-label='Update Channel' id=channel disabled><option value='' selected hidden disabled></option><option value=github>Release</option><option value=github_nightly>Nightly</option></select>"));
    html.push_str(&link(
        route("/options/valetudo/analytics"),
        "Learn how we use your data",
    ));
    if supported("Duststreaming") {
        html.push_str("<br><div id=camera-row>");
        html.push_str(&row(
            "Videocam",
            "Camera Streaming",
            "See what your robot sees",
            "<button class=outlined disabled>Enable</button>",
        ));
        html.push_str("</div>");
    }
    html.push_str("<br>");
    html.push_str(&row("Download","Settings Backup","Download a JSON copy of the friendly name, update channel, NTP and network advertisement settings. Credentials are excluded.",
        "<button class=outlined data-action=settings-backup>Download</button>"));
    host.set_inner_html(&html);
    // Independent queries keep slow camera properties from blocking the
    // name, update provider, restore action or analytics link.
    futures_util::join!(
        async {
            let name = api::get(api::NAME).await;
            if host.is_connected() {
                if let Ok(data) = name {
                    show_name(&data)
                }
                disable("edit-name", false)
            }
        },
        async {
            let result = api::get(api::UPDATE).await;
            if host.is_connected()
                && let Some(select) =
                    el("channel").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
            {
                match result {
                    Ok(data) => {
                        select.set_value(text(&data["updateProvider"]));
                        select.set_disabled(false);
                    }
                    Err(_) => select.set_outer_html("<span class=error>Error</span>"),
                }
            }
        },
        camera_row(host),
        async {
            if supported("Duststreaming") {
                let _ = api::get(RUNTIME).await;
            }
        }
    );
}
fn show_name(data: &Value) {
    let name = text(&data["friendlyName"]);
    set_text(
        "name-description",
        if name.is_empty() { DESCRIPTION } else { name },
    )
}
async fn camera_row(host: &Element) {
    if !supported("Duststreaming") {
        return;
    }
    let (config, props) = futures_util::join!(api::get(api::CAMERA), api::get(api::CAMERA_PROPS));
    if host.is_connected() {
        let enabled = camera() == Some(true);
        let subtitle = if !enabled {
            "See what your robot sees"
        } else if props
            .as_ref()
            .is_ok_and(|p| p["duststreamerInstalled"] == true)
        {
            "Rockwell - Somebody's Watching Me ♫"
        } else {
            "<button data-action=instructions>Setup incomplete</button>"
        };
        let button = if config.is_err() || props.is_err() {
            "<span class=error>Error</span>"
        } else if enabled {
            "<button id=camera-setting class=outlined data-action=camera>Disable</button>"
        } else {
            "<button id=camera-setting class=outlined data-action=camera>Enable</button>"
        };
        super::set_html(
            "camera-row",
            &row("Videocam", "Camera Streaming", subtitle, button),
        );
    }
}
pub async fn channel() {
    let Some(select) = el("channel").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok()) else {
        return;
    };
    let previous = api::cached(api::UPDATE);
    let provider = select.value();
    if !matches!(provider.as_str(), "github" | "github_nightly") {
        if let Some(v) = previous {
            select.set_value(text(&v["updateProvider"]))
        }
        return;
    }
    select.set_disabled(true);
    let result = api::save(api::UPDATE, json!({"updateProvider":provider})).await;
    if let Err(error) = &result {
        toast(&format!(
            "An error occurred while updating Updater settings: {error}"
        ))
    }
    if let Some(v) = result.ok().or(previous) {
        select.set_value(text(&v["updateProvider"]))
    }
    select.set_disabled(false);
}
fn privacy() {
    modal(
        "Are you sure you want to enable camera streaming?",
        include_str!("copy/privacy.html"),
        "<button id=consent data-action=camera-enable disabled>I understand (60s)</button><button data-action=cancel>Cancel</button>",
    );
    spawn_local(async {
        let Some(button) = el("consent") else { return };
        // Count only complete seconds with uninterrupted focus. Each
        // listener belongs to this button, even across a close and reopen.
        let focused = std::rc::Rc::new(std::cell::Cell::new(
            super::document().has_focus().unwrap_or(false),
        ));
        let lost_focus = std::rc::Rc::new(std::cell::Cell::new(false));
        let _blur = EventListener::new(&window(), "blur", {
            let focused = focused.clone();
            let lost_focus = lost_focus.clone();
            move |_| {
                focused.set(false);
                lost_focus.set(true)
            }
        });
        let _focus = EventListener::new(&window(), "focus", {
            let focused = focused.clone();
            move |_| focused.set(true)
        });
        let mut buffer = String::new();
        let _keys = EventListener::new(&window(), "keydown", {
            let button = button.clone();
            move |e| {
                if button.is_connected()
                    && dialog("modal").is_some_and(|d| d.open())
                    && let Some(k) = e.dyn_ref::<KeyboardEvent>()
                    && k.key().encode_utf16().count() == 1
                {
                    buffer.push_str(&k.key());
                    if buffer.ends_with("skip") {
                        let _ = button.remove_attribute("disabled");
                        button.set_text_content(Some("I understand"));
                        buffer.clear();
                    }
                    if buffer.chars().count() > 4 {
                        buffer.remove(0);
                    }
                }
            }
        });
        let mut seconds = 60;
        while seconds > 0 {
            let active = focused.get();
            lost_focus.set(false);
            TimeoutFuture::new(1000).await;
            if !button.is_connected()
                || !dialog("modal").is_some_and(|d| d.open())
                || !button.has_attribute("disabled")
            {
                return;
            }
            if active && focused.get() && !lost_focus.get() {
                seconds -= 1;
                button.set_text_content(Some(&format!("I understand ({seconds}s)")));
            }
        }
        button.set_text_content(Some("I understand"));
        let _ = button.remove_attribute("disabled");
    });
}
fn instructions() {
    let path = api::cached(RUNTIME)
        .and_then(|v| {
            let path = v["execPath"].as_str().filter(|p| !p.is_empty())?;
            let slash = if path.contains('/') { '/' } else { '\\' };
            let end = path.rfind(slash).map_or(0, |i| i + 1);
            Some(format!("{}duststreamer", &path[..end]))
        })
        .unwrap_or_else(|| "undefined".into());
    modal(
        "You're not done yet!",
        &include_str!("copy/instructions.html").replace("${binaryPath}", &esc(&path)),
        "<button data-action=cancel>Understood</button>",
    );
}
pub async fn action(action: &str) -> Result<(), String> {
    match action {
        "save" => save().await?,
        "restore" => confirm(
            "Restore default Valetudo configuration?",
            "Are you sure that you want to restore the default configuration? This will not affect Wi-Fi settings, Map data etc.",
            "restore-confirm",
        ),
        "restore-confirm" => {
            close("modal");
            disable("restore", true);
            let result = api::put(
                "/valetudo/action",
                json!({"action":"restoreDefaultConfiguration"}),
            )
            .await;
            if let Err(e) = result {
                disable("restore", false);
                return Err(format!(
                    "An error occurred while updating Config Restore settings: {e}"
                ));
            }
            api::invalidate_settings();
            let (info, _, _) = futures_util::join!(
                api::get(api::INFO),
                api::get(api::VERSION),
                super::notices::refresh(true)
            );
            if supported("Duststreaming") {
                let _ = api::get(api::CAMERA).await;
            }
            navigate();
            if !super::HIDDEN.get() && info.is_ok_and(|v| v["welcomeDialogDismissed"] == false) {
                setup::welcome()
            }
        }
        "edit-name" => {
            let old = api::cached(api::NAME).unwrap_or_default();
            modal(
                "Custom Friendly Name",
                &format!(
                    "<p>{DESCRIPTION}</p>{}",
                    entry(
                        "friendly",
                        "Custom Friendly Name",
                        text(&old["friendlyName"]),
                        "autofocus"
                    )
                ),
                "<button data-action=save-name>Save</button><button data-action=cancel>Cancel</button>",
            );
        }
        "save-name" => {
            let name = friendly_name(&value("friendly"));
            let page = el("page");
            close("modal");
            disable("edit-name", true);
            let saved = api::save(api::NAME, json!({"friendlyName":name})).await;
            disable("edit-name", false);
            let saved = saved.map_err(|e| {
                format!("An error occurred while updating Valetudo Customizations settings: {e}")
            })?;
            api::invalidate("/networkadvertisement/properties");
            if page.is_some_and(|p| p.is_connected()) {
                show_name(&saved)
            }
        }
        "camera" if camera() == Some(true) => confirm(
            "Disable camera streaming?",
            "This will also delete the duststreamer, so that it cannot be re-enabled with HTTP access alone.",
            "camera-disable",
        ),
        "camera" => privacy(),
        "camera-enable" | "camera-disable" => {
            let enabled = action == "camera-enable";
            let installed =
                api::cached(api::CAMERA_PROPS).is_some_and(|v| v["duststreamerInstalled"] == true);
            let page = el("page");
            close("modal");
            disable("camera-setting", true);
            let result = api::save(api::CAMERA, json!({"enabled":enabled})).await;
            disable("camera-setting", false);
            result?;
            api::invalidate(api::CAMERA_PROPS);
            drawer();
            if let Some(page) = page.filter(|p| p.is_connected()) {
                if enabled && !installed {
                    instructions()
                }
                camera_row(&page).await;
            }
        }
        "instructions" => instructions(),
        _ => {}
    }
    Ok(())
}
