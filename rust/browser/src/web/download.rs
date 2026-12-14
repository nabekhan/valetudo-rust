//! Local JSON downloads shared by the map and settings screens.
use super::document;
use gloo_timers::callback::Timeout;
use wasm_bindgen::JsCast;
use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, Url};

pub(super) fn json(prefix: &str, system: &str, data: &serde_json::Value) -> Result<(), String> {
    let timestamp = String::from(js_sys::Date::new_0().to_iso_string());
    let stamp = timestamp
        .split('.')
        .next()
        .unwrap_or(&timestamp)
        .replace(':', "-");

    let link = document()
        .create_element("a")
        .map_err(|_| "Could not create link")?
        .dyn_into::<HtmlAnchorElement>()
        .map_err(|_| "Could not create link")?;
    let options = BlobPropertyBag::new();
    options.set_type("application/json");
    let parts = js_sys::Array::of1(&format!("{data:#}").into());
    let blob = Blob::new_with_str_sequence_and_options(&parts, &options)
        .map_err(|_| "Could not create JSON download")?;
    let url =
        Url::create_object_url_with_blob(&blob).map_err(|_| "Could not create download URL")?;
    link.set_href(&url);
    link.set_download(&format!("{prefix}-{system}-{stamp}.json"));
    link.click();
    Timeout::new(1000, move || {
        let _ = Url::revoke_object_url(&url);
    })
    .forget();
    Ok(())
}
