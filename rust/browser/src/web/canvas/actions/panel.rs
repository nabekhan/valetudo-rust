//! Render the map action strip and room dialogs without rebuilding the canvas.
use super::{Host, TOOLS, property_path};
use crate::{
    Material, View,
    editor::Mode,
    web::{esc, icon, input, modal, set_html, supported},
};
use serde_json::Value;
use std::fmt::Write;

fn mode_label(mode: Mode) -> String {
    let (image, text) = match mode {
        Mode::Rooms => ("Dashboard", "Segments"),
        Mode::Zones => ("CropSquare", "Zones"),
        Mode::GoTo => ("Room", "Go To"),
        _ => ("Help", "None"),
    };
    format!("{}{text}", icon(image))
}

fn button(name: &str, label: &str, enabled: bool) -> String {
    let disabled = if enabled { "" } else { " disabled" };
    let image = match name {
        "zone" => "Add",
        "wall" => "AddVirtualWall",
        "no-go" => "AddNoGoArea",
        "no-mop" => "AddNoMopArea",
        "threshold" => "AddThreshold",
        "curtain" => "AddCurtain",
        "ramp" => "AddRamp",
        "join" => "JoinFull",
        "split" => "ContentCut",
        "cut" => "AddCuttingLine",
        "rename" => "Rename",
        "material" => "Dashboard",
        "run" => "PlayArrow",
        "clear" => "Clear",
        "save" => "Save",
        "retry" | "refresh" => "Refresh",
        _ => "Help",
    };
    format!(
        r#"<button data-action="edit-{name}"{disabled}>{}{label}</button>"#,
        icon(image)
    )
}

fn material_label(raw: &str) -> &str {
    match raw {
        "generic" => "Generic",
        "tile" => "Tile",
        "wood" => "Wood",
        "wood_horizontal" => "Wood (Horizontal)",
        "wood_vertical" => "Wood (Vertical)",
        "carpet" => "Carpet",
        "carpet_low" => "Carpet (Low)",
        "carpet_high" => "Carpet (High)",
        _ => raw,
    }
}

impl Host {
    pub(in crate::web::canvas) fn render_controls(&mut self) {
        if self.editor.mode == Mode::Passive {
            return;
        }
        if matches!(self.editor.mode, Mode::Restrictions | Mode::Annotations) && !self.allowed() {
            self.panel.expanded = false;
        }
        let html =
            if self.scene.as_ref().is_some_and(|s| s.layer.is_some()) && self.transform.is_some() {
                self.panel_html()
            } else {
                String::new()
            };
        // Keep pointer targets and keyboard focus stable on unrelated SSE events.
        if self.panel.html != html {
            self.panel.hold = None;
            set_html("map-panel", &html);
            self.panel.html = html;
        }
    }

    fn panel_html(&self) -> String {
        let mode = self.editor.mode;
        let mut html = String::new();
        if self.view == View::Live {
            let _ = write!(
                html,
                r#"<div class="target-modes"><button title="Map Mode Selector" aria-label="Map Mode Selector" aria-expanded="{}" data-action="edit-modes">{}</button>"#,
                self.panel.expanded,
                mode_label(mode)
            );
            if self.panel.expanded {
                for m in Mode::supported(supported) {
                    let _ = write!(
                        html,
                        r#"<button data-action="edit-mode" data-mode="{}" aria-pressed="{}">{}</button>"#,
                        m.key(),
                        m == mode,
                        mode_label(m)
                    );
                }
            }
            html.push_str("</div>");
        } else {
            let _ = write!(
                html,
                r#"<button class="round map-help" data-action="edit-help" title="Help" aria-label="Help">{}</button>"#,
                icon("Help")
            );
        }
        html.push_str(r#"<div class="map-actions">"#);
        let props = self.props();
        let properties = props.as_deref().unwrap_or(&Value::Null);
        if mode != Mode::Segments
            && let Some(path) = property_path(mode)
            && properties.is_null()
        {
            let name = path.split('/').nth(3).unwrap_or("map");
            if self.panel.failed || props.is_some() {
                let _ = write!(
                    html,
                    "<small>Error loading {name} properties</small>{}",
                    button("retry", "Retry", true)
                );
            } else {
                html.push_str("<span class=spinner role=progressbar></span>");
            }
        } else {
            match mode {
                Mode::Rooms | Mode::Zones | Mode::GoTo => self.live_buttons(&mut html, properties),
                Mode::Segments => self.segment_buttons(&mut html, properties),
                Mode::Restrictions | Mode::Annotations => self.shape_buttons(&mut html, properties),
                Mode::Passive => {}
            }
        }
        if self.panel.busy {
            html.push_str("<span class=spinner role=progressbar></span>");
        }
        html.push_str("</div>");
        html
    }

    fn live_buttons(&self, html: &mut String, props: &Value) {
        let ids = self.selection.ids();
        let count = self.editor.clients.len();
        let mode = self.editor.mode;
        let (label, warning) = match mode {
            Mode::Rooms => (
                format!("Clean {} segments", ids.len()),
                "Cannot start segment cleaning while the robot is busy",
            ),
            Mode::Zones => (
                format!("Clean {count} zones"),
                "Cannot start zone cleaning while the robot is busy",
            ),
            _ => (
                "Go To Location".into(),
                "Cannot go to point while the robot is busy",
            ),
        };
        let pending = !ids.is_empty() || self.editor.pending();
        let ready = !self.panel.busy;
        let allowed = self.allowed();
        html.push_str(&button("run", &label, pending && ready && allowed));
        if props["iterationCount"]["max"].as_u64().unwrap_or(1) > 1 {
            let _ = write!(
                html,
                r#"<button title="Iteration Count" aria-label="Iteration Count" data-action="edit-iterations">{}{}×</button>"#,
                icon("Repeat"),
                self.editor.iterations
            );
        }
        if mode == Mode::Zones {
            let max = props["zoneCount"]["max"].as_u64().unwrap_or_default();
            html.push_str(&button(
                "zone",
                &format!("Add ({count}/{max})"),
                ready && (count as u64) < max,
            ));
        }
        if pending {
            html.push_str(&button("clear", "Clear", ready || mode != Mode::Zones));
        }
        if !allowed && (pending || mode != Mode::Rooms) {
            let _ = write!(html, "<small>{warning}</small>");
        }
    }

    fn room<'a>(&'a self, id: &'a str) -> (&'a str, Material) {
        self.scene
            .as_ref()
            .and_then(|s| {
                s.map
                    .labels()
                    .find(|l| l.metadata.segment_id.as_deref() == Some(id))
            })
            .map(|l| {
                (
                    l.metadata.name.as_deref().unwrap_or(id),
                    l.metadata.material,
                )
            })
            .unwrap_or((id, Material::Generic))
    }

    fn segment_buttons(&self, html: &mut String, props: &Value) {
        let ids = self.selection.ids();
        let docked = self.allowed();
        let ready = docked && !self.panel.busy;
        let can_edit = supported("MapSegmentEdit");
        if let Some(id) = ids.first() {
            let name = esc(self.room(id).0);
            if !self.editor.pending() {
                if can_edit {
                    let second = ids
                        .get(1)
                        .map_or_else(|| "?".into(), |s| esc(self.room(s).0));
                    html.push_str(&button(
                        "join",
                        &format!("Join {name} and {second}"),
                        ready && ids.len() == 2,
                    ));
                }
                if ids.len() == 1 {
                    if supported("MapSegmentRename") {
                        html.push_str(&button("rename", "Rename", ready));
                    }
                    if supported("MapSegmentMaterialControl") {
                        if self.panel.failed {
                            html.push_str(&button("retry", "Retry materials", true));
                        } else {
                            html.push_str(&button(
                                "material",
                                "Material",
                                ready
                                    && props["supportedMaterials"]
                                        .as_array()
                                        .is_some_and(|v| !v.is_empty()),
                            ));
                        }
                    }
                    if can_edit {
                        html.push_str(&button("cut", "Cutting Line", ready));
                    }
                }
            } else if can_edit && ids.len() == 1 {
                html.push_str(&button("split", &format!("Split {name}"), ready));
            }
        }
        if !ids.is_empty() || self.editor.pending() {
            html.push_str(&button("clear", "Clear", true));
        }
        if !docked {
            html.push_str("<small>Editing segments requires the robot to be docked</small>");
        } else if ids.is_empty() {
            html.push_str("<small>Please select a segment to start editing</small>");
        }
    }

    fn shape_buttons(&self, html: &mut String, props: &Value) {
        if !self.allowed() {
            let noun = if self.editor.mode == Mode::Restrictions {
                "virtual restrictions"
            } else {
                "map annotations"
            };
            let _ = write!(
                html,
                "<small>Editing {noun} requires the robot to be docked</small>"
            );
            return;
        }
        html.push_str(&button("save", "Save", !self.panel.busy));
        if self.panel.expanded {
            html.push_str(
                r#"<div class="map-dismiss" data-action="edit-dismiss" aria-hidden="true"></div>"#,
            );
        }
        html.push_str("<div class=map-add>");
        let _ = write!(
            html,
            r#"<button data-action="edit-add" aria-expanded="{}"{}>{}Add</button>"#,
            self.panel.expanded,
            if self.panel.busy { " disabled" } else { "" },
            icon("Add")
        );

        if self.panel.expanded {
            html.push_str("<div>");
            for (tool, key, name) in TOOLS {
                if tool.available(self.editor.mode, props) {
                    let count = self
                        .editor
                        .clients
                        .iter()
                        .filter(|c| c.tool == tool)
                        .count();
                    html.push_str(&button(key, &format!("{name} ({count})"), !self.panel.busy));
                }
            }
            html.push_str("</div>");
        }
        html.push_str("</div>");
        html.push_str(&button("clear", "Clear", self.editor.pending()));
        html.push_str(&button("refresh", "Refresh", true));
    }

    pub(super) fn segment_dialog(&self, rename: bool, props: &Value) {
        let [id] = self.selection.ids() else { return };
        let (name, material) = self.room(id);
        let original_name = name;
        let name = esc(name);
        let cancel = r#"<button data-action="cancel">Cancel</button>"#;
        if rename {
            modal(
                "Rename Segment",
                &format!(
                    r#"<p>How should the segment ‘{name}’ be called?</p><label>Segment name<input id="segment-name" autofocus></label>"#
                ),
                &format!(
                    r#"{cancel}<button id="rename-submit" data-action="edit-rename-submit">Rename</button>"#
                ),
            );
            if let Some(input) = input("segment-name") {
                input.set_value(original_name);
                input.select();
            }
        } else {
            let current = match material {
                Material::Generic | Material::Unknown => "generic",
                Material::Wood => "wood",
                Material::WoodVertical => "wood_vertical",
                Material::WoodHorizontal => "wood_horizontal",
                Material::Tile => "tile",
                Material::Carpet => "carpet",
                Material::CarpetLow => "carpet_low",
                Material::CarpetHigh => "carpet_high",
            };
            let mut body =
                format!("<p>What material is the floor of segment ‘{name}’ made of?</p>");
            for v in props["supportedMaterials"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let checked = if v == current { " checked" } else { "" };
                let _ = write!(
                    body,
                    r#"<label class="check"><input type="radio" name="material" value="{}"{checked}> {}</label>"#,
                    esc(v),
                    esc(material_label(v))
                );
            }
            modal(
                "Segment Material",
                &body,
                &format!(r#"{cancel}<button data-action="edit-material-submit">Save</button>"#),
            );
        }
    }
}
