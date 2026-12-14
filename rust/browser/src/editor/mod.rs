//! Map client structures and command contracts shared by the canvas and tests.
use crate::{
    Dpi, EntityKind, Point, PreparedMap, Rect, Transform, View,
    edit::{Drag, Handles, Shape, Tap},
};
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Passive,
    Rooms,
    Zones,
    GoTo,
    Segments,
    Restrictions,
    Annotations,
}

impl Mode {
    pub fn supported(has: impl Fn(&str) -> bool) -> Vec<Self> {
        [
            (Self::Rooms, "MapSegmentation"),
            (Self::Zones, "ZoneCleaning"),
            (Self::GoTo, "GoToLocation"),
        ]
        .into_iter()
        .filter_map(|(mode, cap)| has(cap).then_some(mode))
        .collect()
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Rooms => "segments",
            Self::Zones => "zones",
            Self::GoTo => "goto",
            _ => "none",
        }
    }

    pub fn restore(modes: &[Self], previous: Option<&str>) -> Self {
        modes
            .iter()
            .find(|m| Some(m.key()) == previous)
            .or_else(|| modes.first())
            .copied()
            .unwrap_or(Self::Passive)
    }

    pub fn allowed(self, status: &str) -> bool {
        match self {
            Self::Passive => false,
            Self::Rooms | Self::Zones | Self::GoTo => {
                matches!(status, "idle" | "docked" | "paused" | "returning" | "error")
            }
            _ => status == "docked",
        }
    }
}

// Each client owns its activation state. The source visits clients in insertion
// order and stops on the first hit, even when several overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Zone,
    Cut,
    Wall,
    NoGo,
    NoMop,
    Threshold,
    Curtain,
    Ramp,
}

impl Tool {
    fn shape(self, center: Point) -> Shape {
        let radius = match self {
            Self::Threshold | Self::Curtain => 10.,
            Self::Ramp => 5.,
            _ => 15.,
        };
        let delta = Point::new(radius, radius);
        let rect = Rect::new(center - delta, center + delta);
        match self {
            Self::Zone => Shape::Zone(rect),
            Self::NoGo | Self::NoMop => Shape::Restriction(rect.corners()),
            Self::Ramp => Shape::Ramp(rect.corners()),
            _ => Shape::Line([rect.min, rect.max]),
        }
    }

    pub fn available(self, mode: Mode, props: &Value) -> bool {
        match (mode, self) {
            (Mode::Restrictions, Self::Wall)
            | (Mode::Segments, Self::Cut)
            | (Mode::Zones, Self::Zone) => true,
            (Mode::Restrictions, Self::NoGo) => {
                includes(props, "supportedRestrictedZoneTypes", "regular")
            }
            (Mode::Restrictions, Self::NoMop) => {
                includes(props, "supportedRestrictedZoneTypes", "mop")
            }
            (Mode::Annotations, Self::Threshold) => {
                includes(props, "supportedAnnotationTypes", "threshold")
            }
            (Mode::Annotations, Self::Curtain) => {
                includes(props, "supportedAnnotationTypes", "curtain")
            }
            (Mode::Annotations, Self::Ramp) => includes(props, "supportedAnnotationTypes", "ramp"),
            _ => false,
        }
    }
}

fn includes(props: &Value, key: &str, item: &str) -> bool {
    props[key]
        .as_array()
        .is_some_and(|v| v.iter().any(|s| s == item))
}

#[derive(Debug)]
pub(crate) struct Client {
    pub tool: Tool,
    pub shape: Shape,
    pub active: bool,
    capture: Option<Drag>,
}

// Intrinsic dimensions of delete_zone, scale_zone, move_zone and rotate_zone.
const ICON: Point = Point::new(32., 32.);
const HANDLES: Handles = Handles {
    delete: ICON,
    resize: ICON,
    rotate: ICON,
};

#[derive(Debug)]
pub(crate) struct Editor {
    pub mode: Mode,
    pub iterations: u64,
    pub target: Option<Point>,
    pub clients: Vec<Client>,
}

#[derive(Debug)]
pub(crate) enum Action<'a> {
    Run,
    Join,
    Split,
    Rename(&'a str),
    Material(&'a str),
    Save,
}

#[derive(Debug)]
pub(crate) struct Command {
    pub capability: &'static str,
    pub body: Value,
}

impl Editor {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            iterations: 1,
            target: None,
            clients: Vec::new(),
        }
    }

    pub fn pending(&self) -> bool {
        self.target.is_some() || !self.clients.is_empty()
    }

    pub fn cycle(&mut self, props: &Value) {
        let max = props["iterationCount"]["max"].as_u64().unwrap_or(1).max(1);
        self.iterations = self.iterations % max + 1;
    }

    pub fn clear(&mut self) {
        self.target = None;
        self.clients.clear();
    }

    pub fn reload(&mut self, map: &PreparedMap) {
        let view = match self.mode {
            Mode::Restrictions => View::Restrictions,
            Mode::Annotations => View::Annotations,
            _ => return,
        };
        self.clients = map
            .editable(view)
            .filter_map(|(kind, shape)| {
                let tool = match kind {
                    EntityKind::VirtualWall => Tool::Wall,
                    EntityKind::NoGoArea => Tool::NoGo,
                    EntityKind::NoMopArea => Tool::NoMop,
                    EntityKind::Threshold => Tool::Threshold,
                    EntityKind::Curtain => Tool::Curtain,
                    EntityKind::Ramp => Tool::Ramp,
                    _ => return None,
                };
                Some(Client {
                    tool,
                    shape,
                    active: false,
                    capture: None,
                })
            })
            .collect();
    }

    pub fn add(&mut self, tool: Tool, center: Point, ids: &[String], props: &Value) -> bool {
        if !tool.available(self.mode, props)
            || tool == Tool::Cut && (ids.len() != 1 || self.pending())
            || tool == Tool::Zone
                && self.clients.len() as u64
                    >= props["zoneCount"]["max"].as_u64().unwrap_or_default()
        {
            return false;
        }
        self.clients.push(Client {
            tool,
            shape: tool.shape(center),
            active: true,
            capture: None,
        });
        true
    }

    pub fn tap(&mut self, transform: Transform, dpi: Dpi, p: Point) -> bool {
        for (i, client) in self.clients.iter_mut().enumerate() {
            match client
                .shape
                .tap(transform, dpi, p, client.active.then_some(HANDLES))
            {
                Tap::Outside => client.active = false,
                Tap::Handle => return true,
                Tap::Body => {
                    client.active = true;
                    return true;
                }
                Tap::Delete => {
                    self.clients.remove(i);
                    return true;
                }
            }
        }
        false
    }

    pub fn drag(
        &mut self,
        transform: Transform,
        dpi: Dpi,
        last: Point,
        current: Point,
        pixel_size: f64,
    ) -> bool {
        for client in self.clients.iter_mut().filter(|c| c.active) {
            let Some(mode) = client
                .capture
                .or_else(|| client.shape.drag_target(transform, dpi, last, HANDLES))
            else {
                if matches!(client.shape, Shape::Zone(_) | Shape::Restriction(_)) {
                    client.active = false;
                }
                continue;
            };
            if let Some(next) = client
                .shape
                .drag(mode, transform, last, current, pixel_size)
            {
                client.shape = next;
                if mode != Drag::Move {
                    client.capture = Some(mode)
                }
                return true;
            }
        }
        false
    }

    // BaseMap post-processes every object on pan/pinch end, including
    // inactive lines whose orientation may change to the nearest five degrees.
    pub fn release(&mut self) {
        for client in &mut self.clients {
            client.capture = None;
            client.shape = client.shape.snap();
        }
    }

    pub fn command(
        &self,
        action: Action<'_>,
        map: &PreparedMap,
        ids: &[String],
        props: &Value,
    ) -> Option<Command> {
        let cm = |p| {
            let p = map.pixels_to_cm(p);
            json!({"x":p.x as i64,"y":p.y as i64})
        };
        let corners = |points: [Point; 4]| {
            let [a, b, c, d] = points.map(cm);
            json!({"pA":a,"pB":b,"pC":c,"pD":d})
        };
        let shapes = |tool| {
            self.clients
                .iter()
                .filter(move |c| c.tool == tool)
                .map(|c| c.shape)
        };
        let (capability, body) = match (self.mode, action, ids, self.clients.as_slice()) {
            (Mode::Rooms, Action::Run, [_, ..], _) => (
                "MapSegmentation",
                json!({
                    "action":"start_segment_action","segment_ids":ids,"iterations":self.iterations,
                    "customOrder":props["customOrderSupport"]==true
                }),
            ),
            (Mode::GoTo, Action::Run, _, _) => (
                "GoToLocation",
                json!({"action":"goto","coordinates":cm(self.target?)}),
            ),
            (Mode::Zones, Action::Run, _, [_, ..]) => {
                let mut zones = Vec::new();
                for c in &self.clients {
                    let Shape::Zone(r) = c.shape else { return None };
                    zones.push(json!({"points":corners(r.corners())}));
                }
                (
                    "ZoneCleaning",
                    json!({"action":"clean","zones":zones,"iterations":self.iterations}),
                )
            }
            (Mode::Segments, Action::Join, [a, b], []) => (
                "MapSegmentEdit",
                json!({"action":"join_segments","segment_a_id":a,"segment_b_id":b}),
            ),
            (
                Mode::Segments,
                Action::Split,
                [id],
                [
                    Client {
                        tool: Tool::Cut,
                        shape: Shape::Line([a, b]),
                        ..
                    },
                ],
            ) => (
                "MapSegmentEdit",
                json!({"action":"split_segment","segment_id":id,"pA":cm(*a),"pB":cm(*b)}),
            ),
            (Mode::Segments, Action::Rename(name), [id], []) => (
                "MapSegmentRename",
                json!({"action":"rename_segment","segment_id":id,"name":name.trim()}),
            ),
            (Mode::Segments, Action::Material(material), [id], [])
                if includes(props, "supportedMaterials", material) =>
            {
                (
                    "MapSegmentMaterialControl",
                    json!({"action":"set_material","segment_id":id,"material":material}),
                )
            }
            (Mode::Restrictions, Action::Save, _, _) => {
                let mut walls = Vec::new();
                let mut zones = Vec::new();
                for line in shapes(Tool::Wall) {
                    let Shape::Line([a, b]) = line else {
                        return None;
                    };
                    walls.push(json!({"points":{"pA":cm(a),"pB":cm(b)}}));
                }
                for (tool, kind) in [(Tool::NoGo, "regular"), (Tool::NoMop, "mop")] {
                    for shape in shapes(tool) {
                        let Shape::Restriction(points) = shape else {
                            return None;
                        };
                        zones.push(json!({"type":kind,"points":corners(points)}));
                    }
                }
                (
                    "CombinedVirtualRestrictions",
                    json!({"virtualWalls":walls,"restrictedZones":zones}),
                )
            }
            (Mode::Annotations, Action::Save, _, _) => {
                let mut annotations = Vec::new();
                for (tool, kind) in [
                    (Tool::Threshold, "threshold"),
                    (Tool::Curtain, "curtain"),
                    (Tool::Ramp, "ramp"),
                ] {
                    for shape in shapes(tool) {
                        let points = match shape {
                            Shape::Line(line) => json!(line.map(cm)),
                            Shape::Ramp(poly) => json!(poly.map(cm)),
                            _ => return None,
                        };
                        annotations.push(json!({"type":kind,"points":points}));
                    }
                }
                ("MapAnnotations", Value::Array(annotations))
            }
            _ => return None,
        };
        Some(Command { capability, body })
    }
}

// Preserve all firmware metadata, including fields the renderer does not consume.
pub(crate) fn export(raw: &Value) -> Result<Value, crate::MapError> {
    use crate::MapError;
    let mut data = raw.clone();
    let mut remaining = crate::map::MAX_PIXELS;
    if data["metaData"]["version"] == 2
        && let Some(layers) = data["layers"].as_array_mut()
    {
        for layer in layers {
            if !layer["pixels"].as_array().is_some_and(Vec::is_empty) {
                continue;
            }
            let Some(runs) = layer["compressedPixels"]
                .as_array()
                .filter(|r| !r.is_empty())
            else {
                continue;
            };
            let (runs, tail) = runs.as_chunks::<3>();
            if !tail.is_empty() {
                return Err(MapError::IncompleteRun);
            }
            let mut pixels = Vec::new();
            for run in runs {
                let [Some(x), Some(y), Some(count)] = run.each_ref().map(Value::as_u64) else {
                    return Err(MapError::InvalidBounds);
                };
                let count = usize::try_from(count).map_err(|_| MapError::TooLarge)?;
                remaining = remaining.checked_sub(count).ok_or(MapError::TooLarge)?;
                pixels
                    .try_reserve(count * 2)
                    .map_err(|_| MapError::TooLarge)?;
                for offset in 0..count {
                    pixels.push(Value::from(
                        x.checked_add(offset as u64)
                            .ok_or(MapError::InvalidBounds)?,
                    ));
                    pixels.push(Value::from(y));
                }
            }
            layer["pixels"] = Value::Array(pixels);
            if let Some(obj) = layer.as_object_mut() {
                obj.remove("compressedPixels");
            }
        }
    }
    Ok(data)
}
