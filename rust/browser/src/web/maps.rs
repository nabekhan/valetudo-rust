//! Map-management help and export of the current SSE snapshot.
use super::{api, modal};
use crate::{editor, shell::Stream};
pub(super) fn help(topic: &str) {
    let (title, body) = match topic {
        "segments" => ("Segment Management", include_str!("copy/SegmentEdit.html")),
        "virtual_restrictions" => (
            "Virtual Restriction Management",
            include_str!("copy/VirtualRestrictionEdit.html"),
        ),
        "annotations" => ("Map Annotations", include_str!("copy/MapAnnotations.html")),
        "utilities" => ("Map Utilities", include_str!("copy/MapUtilities.html")),
        _ => ("Map Management", include_str!("copy/MapManagement.html")),
    };
    modal(
        title,
        body,
        "<button data-action=cancel autofocus>OK</button>",
    );
}

pub(super) fn download() -> Result<(), String> {
    let info = api::cached(api::INFO).ok_or("No Valetudo information")?;
    let map = api::cached(Stream::Map.path())
        .filter(|v| !v.is_null())
        .ok_or("No map data")?;
    let data = editor::export(&map).map_err(|e| e.to_string())?;
    let system = info["systemId"].as_str().unwrap_or("undefined");
    super::download::json("ValetudoMapExport", system, &data)
}
