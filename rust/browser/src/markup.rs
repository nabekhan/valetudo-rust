//! HTML helpers shared by the shell and pure Rust view renderers.
pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
pub(crate) fn icon(id: &str) -> String {
    format!(r#"<svg class="icon" aria-hidden="true"><use href="icons.svg#{id}"></use></svg>"#)
}
