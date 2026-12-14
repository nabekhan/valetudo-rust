use crate::{
    EntityKind, EntityMetadata, Frame, Layer, LayerKind, LayerMetadata, Point, PreparedMap,
    Transform,
};

/// Map presentation determines overlay filtering and room selection limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// Normal map with all structures.
    Live,
    /// Coverage map without labels.
    Coverage,
    /// Room editor with at most two selected rooms.
    Segments,
    /// Restriction editor, where editable objects are client structures.
    Restrictions,
    /// Annotation editor.
    Annotations,
}

/// Segment marker in map pixels.
#[derive(Debug, Clone, Copy)]
pub struct Label<'a> {
    /// Average or median pixel coordinates.
    pub position: Point,
    /// Label text, room ID and styling.
    pub metadata: &'a LayerMetadata,
}

fn median(values: &mut [u32]) -> f64 {
    let mid = values.len() / 2;
    let even = values.len().is_multiple_of(2);
    let (lower, center, _) = values.select_nth_unstable(mid);
    let value = f64::from(*center);
    if even {
        (value + f64::from(*lower.iter().max().unwrap_or(center))) / 2.
    } else {
        value
    }
}

fn label_position(layer: &Layer) -> Point {
    let d = layer.dimensions;
    if !layer.pixels.is_empty()
        && ((d.x.mid - d.x.avg).abs() >= 8. || (d.y.mid - d.y.avg).abs() >= 8.)
    {
        let (mut x, mut y): (Vec<_>, Vec<_>) = layer.pairs().unzip();
        Point::new(median(&mut x), median(&mut y))
    } else {
        Point::new(d.x.avg, d.y.avg)
    }
}

/// Vector drawing input. All coordinates have already been converted to map pixels.
#[derive(Debug, Clone)]
pub enum Overlay<'a> {
    /// Room marker.
    Label(Label<'a>),
    /// Icon, line or polygon from the snapshot.
    Entity {
        /// Determines the icon or stroke.
        kind: EntityKind,
        /// Pixel vertices in original order.
        points: Vec<Point>,
        /// Optional marker details.
        metadata: &'a EntityMetadata,
    },
}

impl Overlay<'_> {
    fn order(&self) -> u8 {
        use EntityKind::*;
        match self {
            Self::Label(_) => 9,
            Self::Entity { kind, .. } => match kind {
                Carpet => 4,
                NoGoArea | NoMopArea | VirtualWall => 5,
                Threshold | Curtain | Ramp => 6,
                Obstacle => 7,
                ActiveZone | GoToTarget => 10,
                ChargerLocation => 14,
                RobotPosition => 16,
                _ => 0,
            },
        }
    }
}

impl PreparedMap {
    /// Room markers, retaining the order of the supplied layers.
    pub fn labels(&self) -> impl Iterator<Item = Label<'_>> {
        // Median calculation can scan an entire room. Do it only once per snapshot.
        self.label_positions
            .get_or_init(|| {
                self.layers()
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.kind == LayerKind::Segment)
                    .map(|(i, l)| (i, label_position(l)))
                    .collect()
            })
            .iter()
            .map(|&(i, position)| Label {
                position,
                metadata: &self.layers()[i].meta_data,
            })
    }

    /// Build the view's non-path structures in stable canvas paint order.
    pub fn overlays(&self, view: View) -> Vec<Overlay<'_>> {
        use EntityKind::*;
        let mut result = Vec::new();
        for e in &self.data.entities {
            if !matches!(view, View::Live | View::Coverage)
                && !matches!(e.kind, ChargerLocation | Carpet)
            {
                continue;
            }
            let count = match e.kind {
                RobotPosition | ChargerLocation | GoToTarget | Obstacle => 1,
                VirtualWall | Threshold | Curtain => 2,
                NoGoArea | NoMopArea | ActiveZone | Ramp => 4,
                Carpet => e.points.len() / 2,
                Path | PredictedPath | Unknown => continue,
            };
            let points = e
                .coordinates()
                .take(count)
                .map(|p| self.cm_to_pixels(p))
                .collect();
            result.push(Overlay::Entity {
                kind: e.kind,
                points,
                metadata: &e.meta_data,
            });
        }
        if !matches!(view, View::Coverage | View::Restrictions) {
            result.extend(self.labels().map(Overlay::Label));
        }
        result.sort_by_key(Overlay::order);
        result
    }
}

/// Selected room IDs in tap order, independent of subsequent layer reordering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection(Vec<String>);

impl Selection {
    /// Feed these IDs to the raster pass and cleaning controls.
    pub fn ids(&self) -> &[String] {
        &self.0
    }
    /// Drop rooms missing from an updated snapshot.
    pub fn reconcile(&mut self, map: &PreparedMap) {
        self.0.retain(|id| map.colors.contains_key(id));
    }
    /// Remove all selected rooms.
    pub fn clear(&mut self) {
        self.0.clear();
    }
    /// Toggle a room under a canvas tap in live segment mode or the room editor.
    /// The caller handles gesture interception, docking and cutting-line state first.
    pub fn tap(&mut self, frame: &Frame, transform: Transform, screen: Point, view: View) -> bool {
        if !matches!(view, View::Live | View::Segments) {
            return false;
        }
        let Some(id) = transform
            .inverse()
            .and_then(|m| frame.segment_at(m.apply(screen)))
        else {
            return false;
        };
        if let Some(i) = self.0.iter().position(|s| s == id) {
            self.0.remove(i);
        } else if view == View::Segments && self.0.len() >= 2 {
            return false;
        } else {
            self.0.push(id.to_owned());
        }
        true
    }
    /// Roman ordinal when selection order labels are enabled.
    pub fn ordinal(&self, id: &str) -> Option<String> {
        let mut n = self.0.iter().position(|s| s == id)? + 1;
        let mut label = String::new();
        for (v, s) in [
            (90, "XC"),
            (50, "L"),
            (40, "XL"),
            (10, "X"),
            (9, "IX"),
            (5, "V"),
            (4, "IV"),
            (1, "I"),
        ] {
            label.push_str(&s.repeat(n / v));
            n %= v;
        }
        Some(label)
    }
}
