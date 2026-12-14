//! Device pages use independent fieldsets so each capability can load,
//! fail, refresh and commit without replacing drafts in neighboring forms.
mod care;
mod options;
mod stats;
mod system;
pub use options::robot;
pub use system::{edit, html as system_options};

use super::{api, close, document, el, esc, heading, icon, live, modal, supported, toast};
use crate::{
    device::{choice, quirk_command, volume},
    shell::Stream,
};
use gloo_timers::callback::{Interval, Timeout};
use serde_json::{Value, json};
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlInputElement, HtmlSelectElement};

const SPEAKER: &str = "SpeakerVolumeControl";
const VOICE: &str = "VoicePackManagement";
const DND: &str = "DoNotDisturb";
const QUIRKS: &str = "Quirks";
const SUPPLIES: &str = "ConsumableMonitoring";
const STATS: &str = "TotalStatistics";
const MAPS: &str = "MapSnapshot";

thread_local! {
    static POLL:RefCell<Option<Interval>>=const{RefCell::new(None)};
    static ROLLBACK:RefCell<Option<Timeout>>=const{RefCell::new(None)};
}

fn path(cap: &str) -> String {
    format!("{}/{cap}Capability", api::CAPS)
}
fn state(cap: &str) -> Option<Rc<Value>> {
    api::cached(&path(cap))
}
fn properties(cap: &str) -> Option<Rc<Value>> {
    api::cached(&format!("{}/properties", path(cap)))
}
fn fieldset(cap: &str) -> Option<Element> {
    el(&format!("device-{cap}")).filter(|_| supported(cap))
}
fn panel(cap: &str) -> String {
    format!(
        "<fieldset class=device-panel id=device-{cap}><div role=progressbar class=skeleton></div></fieldset>"
    )
}
fn help_button(cap: &str) -> String {
    format!(
        "<button class='round section-help' data-action=device-help data-panel={cap} aria-label=Help>{}</button>",
        icon("Help")
    )
}
pub fn consumables() -> String {
    if !supported(SUPPLIES) {
        return "<p class=error>This robot does not support consumable monitoring.</p>".into();
    }
    format!(
        "{}{}{}",
        help_button(SUPPLIES),
        heading("Consumables", "Monitor and reset consumable states"),
        panel(SUPPLIES)
    )
}
pub fn totals() -> String {
    if supported(STATS) {
        panel(STATS)
    } else {
        "<p class=error>This robot does not support total statistics.</p>".into()
    }
}
pub fn quirks() -> String {
    if !supported(QUIRKS) {
        return "<p class=error>This robot does not support quirks.</p>".into();
    }
    format!(
        "<h2>{}Quirks{}{}</h2>{}",
        icon("Star"),
        help_button(QUIRKS),
        care::reload(QUIRKS),
        panel(QUIRKS)
    )
}
pub fn saved_maps() -> String {
    if !supported(MAPS) {
        return String::new();
    }
    format!(
        "<h2 class=saved-maps>Saved maps{}</h2>{}",
        care::reload(MAPS),
        panel(MAPS)
    )
}

fn paint(cap: &str, host: &Element, reply: api::Reply) {
    if !host.is_connected() {
        return;
    }
    let result = reply.and_then(|data| {
        let props = properties(cap);
        let props = props.as_deref().unwrap_or(&Value::Null);
        match cap {
            SPEAKER => system::speaker(&data),
            DND => system::dnd(&data),
            VOICE => system::voice(&data),
            QUIRKS => return options::quirks(host, &data),
            STATS => stats::render(&data),
            SUPPLIES => care::consumables(&data, props),
            MAPS => care::snapshots(&data),
            _ => return options::render(host, cap, &data, props),
        }
        .map(|html| host.set_inner_html(&html))
    });
    if let Err(error) = result {
        let name = options::SETTINGS
            .iter()
            .find(|s| s.cap == cap)
            .map_or(cap, |s| s.title);
        host.set_inner_html(&format!("<div class=row><span class='grow error'>{name} — {}</span><button data-action=device-refresh data-panel={cap}>Retry</button></div>",esc(&error)));
    }
}

fn lock(host: &Element) -> bool {
    if host.has_attribute("disabled") || !host.is_connected() {
        return false;
    }
    let _ = host.set_attribute("disabled", "");
    let _ = host.set_attribute("aria-busy", "true");
    true
}
fn unlock(host: &Element) {
    let _ = host.remove_attribute("disabled");
    let _ = host.remove_attribute("aria-busy");
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Load {
    Open,
    Poll,
    Retry,
}
async fn load(cap: &str, host: &Element, reason: Load) {
    if !lock(host) {
        return;
    }
    let path = path(cap);
    let read = async {
        if reason == Load::Open && choice(cap).is_none() && cap != MAPS {
            api::get(&path).await
        } else {
            api::refresh(&path).await
        }
    };
    let reply = if cap == SUPPLIES || choice(cap).is_some() {
        let props = format!("{path}/properties");
        if reason == Load::Retry {
            api::invalidate(&props)
        }
        let (properties, data) = futures_util::join!(api::get(&props), read);
        properties.and(data)
    } else {
        read.await
    };
    paint(cap, host, reply);
    unlock(host)
}

pub fn unmount() {
    POLL.take();
    ROLLBACK.take();
}
pub fn mount() {
    for cap in options::SETTINGS
        .iter()
        .map(|s| s.cap)
        .chain([SPEAKER, VOICE, DND, QUIRKS, STATS, SUPPLIES, MAPS])
    {
        let Some(host) = fieldset(cap) else { continue };
        spawn_local(async move { load(cap, &host, Load::Open).await });
        let interval = match cap {
            VOICE => 1000,
            STATS => 60000,
            SUPPLIES => 300000,
            _ => continue,
        };
        POLL.replace(Some(Interval::new(interval, move || {
            if document().hidden() {
                return;
            }
            if cap == VOICE && !state(VOICE).is_some_and(|data| system::working(&data)) {
                return;
            }
            if let Some(host) = fieldset(cap) {
                spawn_local(async move { load(cap, &host, Load::Poll).await });
            }
        })));
    }
}

pub fn consumable_reset() {
    let path = path(SUPPLIES);
    if fieldset(SUPPLIES).is_some() {
        spawn_local(async move {
            let reply = api::after_command(&path).await;
            if let Some(host) = fieldset(SUPPLIES)
                && properties(SUPPLIES).is_some()
            {
                paint(SUPPLIES, &host, reply);
            }
        });
    } else {
        api::invalidate(&path);
    }
}

pub fn visible() {
    for cap in options::SETTINGS
        .iter()
        .map(|s| s.cap)
        .filter(|c| choice(c).is_some())
    {
        if let Some(host) = fieldset(cap) {
            spawn_local(async move { load(cap, &host, Load::Open).await });
        }
    }
    for cap in [STATS, SUPPLIES, VOICE, QUIRKS] {
        if let Some(host) = fieldset(cap) {
            spawn_local(async move {
                if !lock(&host) {
                    return;
                }
                let old = state(cap);
                let data = api::get(&path(cap)).await;
                if !matches!((&old,&data),(Some(a),Ok(b)) if Rc::ptr_eq(a,b)) {
                    paint(cap, &host, data);
                }
                unlock(&host);
            });
        }
    }
}

async fn save(cap: &str, endpoint: &str, body: Value) -> Result<(), String> {
    let host = fieldset(cap).ok_or("Capability unavailable")?;
    if !lock(&host) {
        return Ok(());
    }
    let body_volume = body["value"].as_f64();
    let result = api::put(endpoint, body).await;
    if result.is_ok() {
        if cap == MAPS {
            api::invalidate(Stream::Map.path());
            live::refetch();
        }
        let reply = api::after_command(&path(cap)).await;
        if cap == SPEAKER
            && let Ok(data) = &reply
            && let Some(slider) = super::input("volume")
            && host.contains(Some(&slider))
        {
            let actual = data["volume"].as_f64();
            let previous = slider
                .get_attribute("value")
                .and_then(|v| v.parse::<f64>().ok());
            if previous.is_some() && actual == previous && body_volume != actual {
                // Firmware has not acknowledged a new level yet. Leave the
                // thumb at the requested level until the five-second timeout.
                unlock(&host);
                return result;
            }
            ROLLBACK.take();
        }
        if let Some(current) = fieldset(cap)
            && (current == host || !current.has_attribute("disabled"))
        {
            paint(cap, &current, reply);
        }
    } else if cap != DND
        && cap != VOICE
        && cap != SPEAKER
        && let Some(data) = state(cap)
    {
        paint(cap, &host, Ok(data))
    }
    unlock(&host);
    result
}

fn change_request(e: &Element) -> Option<(&'static str, Value)> {
    if e.id() == "volume" && supported("SpeakerTest") {
        let volume = volume(&e.dyn_ref::<HtmlInputElement>()?.value())?;
        return Some((SPEAKER, volume));
    }
    if let Some(id) = e.get_attribute("data-quirk") {
        let v = e.dyn_ref::<HtmlSelectElement>()?.value();
        return Some((QUIRKS, quirk_command(state(QUIRKS)?.as_ref(), &id, &v)?));
    }
    let attr = e
        .get_attribute("data-toggle")
        .or_else(|| e.get_attribute("data-choice"))?;
    let cap = options::SETTINGS.iter().find(|s| s.cap == attr)?.cap;
    let body = if let Some(choice) = choice(cap) {
        let v = e.dyn_ref::<HtmlSelectElement>()?.value();
        choice.command(properties(cap)?.as_ref(), &v)?
    } else {
        let enabled = e.dyn_ref::<HtmlInputElement>()?.checked();
        json!({"action":if enabled{"enable"}else{"disable"}})
    };
    Some((cap, body))
}

pub fn change(e: &Element) {
    system::edit(&e.id());
    if matches!(
        e.id().as_str(),
        "dnd-enabled" | "dnd-start" | "dnd-end" | "voice-url" | "voice-language" | "voice-hash"
    ) {
        return;
    }
    let Some((cap, body)) = change_request(e) else {
        if let Ok(Some(panel)) = e.closest(".device-panel")
            && let Some(cap) = panel.id().strip_prefix("device-")
            && let Some(data) = state(cap)
        {
            paint(cap, &panel, Ok(data));
        }
        toast("Invalid device setting");
        return;
    };
    let Some(host) = fieldset(cap).filter(|h| h.contains(Some(e)) && !h.has_attribute("disabled"))
    else {
        return;
    };
    if cap == SPEAKER {
        let slider = e.clone();
        ROLLBACK.replace(Some(Timeout::new(5000, move || {
            if slider.is_connected()
                && let Some(data) = state(SPEAKER)
            {
                paint(SPEAKER, &host, Ok(data));
            }
        })));
    }
    spawn_local(async move {
        if let Err(message) = save(cap, &path(cap), body).await {
            toast(&message)
        }
    })
}

pub async fn action(action: &str, target: &Element) -> Result<(), String> {
    let panel = target.get_attribute("data-panel").unwrap_or_default();
    match action {
        "device-refresh" => {
            if let Some(host) = fieldset(&panel) {
                load(&panel, &host, Load::Retry).await
            }
        }
        "device-help" => {
            let (title, html) = match panel.as_str() {
                VOICE => ("Voice packs", include_str!("../copy/Voicepack.html")),
                DND => ("Do not disturb", include_str!("../copy/DoNotDisturb.html")),
                SUPPLIES => ("Consumables", include_str!("../copy/Consumables.html")),
                QUIRKS => ("Quirks", include_str!("../copy/Quirks.html")),
                _ => return Err("Unknown topic".into()),
            };
            modal(title, html, "<button data-action=cancel>Close</button>");
        }
        "device-dnd" => {
            let data = state(DND).ok_or("Missing DND configuration")?;
            save(DND, &path(DND), system::configuration(&data)?).await?;
        }
        "device-voice" => {
            let data = state(VOICE).ok_or("Missing voice pack state")?;
            save(VOICE, &path(VOICE), system::download(&data)?).await?;
        }
        "device-sound" if supported("SpeakerTest") && fieldset(SPEAKER).is_some() => {
            api::put(&path("SpeakerTest"), json!({"action":"play_test_sound"})).await?;
        }
        "device-awards" => {
            let data = state(STATS).ok_or("Missing statistics")?;
            stats::overview(
                &target.get_attribute("data-stat").unwrap_or_default(),
                &data,
            )?;
        }
        "device-reset" => care::confirm_reset(target)?,
        "device-reset-confirm" => {
            let part = care::part(target)?;
            close("modal");
            care::reset(part).await?;
        }
        "device-restore" => care::confirm_restore(target)?,
        "device-restore-confirm" => {
            let (id, _) = care::snapshot(target)?;
            close("modal");
            save(MAPS, &path(MAPS), json!({"action":"restore","id":id})).await?;
        }
        _ => return Err("Unsupported device command".into()),
    }
    Ok(())
}
