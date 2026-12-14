use crate::{Material, Point, render};
use serde::Deserialize;
use std::{collections::BTreeMap, fmt};

/// Bound each raster and the combined number of decoded pixels for wasm32.
pub(crate) const MAX_PIXELS: usize = 16 * 1024 * 1024;

/// The geometry and metadata read by the map views.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Map {
    /// Protocol revision and update key.
    pub meta_data: MapMetadata,
    /// Full map dimensions in centimetres.
    pub size: Point,
    /// Centimetres per map pixel.
    pub pixel_size: f64,
    /// Layers in source order, used to break coloring ties.
    pub layers: Vec<Layer>,
    /// Paths and vector overlays.
    pub entities: Vec<Entity>,
}

/// Map update identity.
#[derive(Debug, Clone, Deserialize)]
pub struct MapMetadata {
    /// Version 2 supports horizontal runs.
    pub version: u32,
    /// Used by the caller to cache prepared frames.
    #[serde(default)]
    pub nonce: String,
}

/// Inclusive extent and label placement statistics for one pixel axis.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Axis {
    /// First pixel.
    pub min: u32,
    /// Last pixel.
    pub max: u32,
    /// Midpoint of the extent.
    pub mid: f64,
    /// Mean of all pixel coordinates.
    pub avg: f64,
}

/// Declared layer bounds in absolute pixels.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Dimensions {
    /// Columns.
    pub x: Axis,
    /// Rows.
    pub y: Axis,
}

/// Layer paint order, back to front.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    /// Unsegmented floor.
    Floor,
    /// Room fill.
    Segment,
    /// Walls obscure room hits.
    Wall,
}

/// Room properties consumed by labels and fills.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LayerMetadata {
    /// Square centimetres.
    pub area: f64,
    /// Opaque room identifier.
    pub segment_id: Option<String>,
    /// User assigned name.
    pub name: Option<String>,
    /// Active cleaning indicator.
    pub active: bool,
    /// Floor texture.
    pub material: Material,
}

/// A raw layer or a decoded layer after preparation.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    /// Paint category.
    #[serde(rename = "type")]
    pub kind: LayerKind,
    /// Room properties.
    #[serde(default)]
    pub meta_data: LayerMetadata,
    /// Alternating x and y values.
    #[serde(default)]
    pub pixels: Vec<u32>,
    /// Horizontal runs of x, y, count.
    #[serde(default)]
    pub compressed_pixels: Option<Vec<u32>>,
    /// Statistics supplied by the map producer.
    pub dimensions: Dimensions,
}

impl Layer {
    /// Absolute pixel pairs, ignoring any unexpanded runs.
    pub fn pairs(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.pixels.as_chunks::<2>().0.iter().map(|p| (p[0], p[1]))
    }

    fn decode(&mut self, version: u32, remaining: &mut usize) -> Result<(), MapError> {
        let Dimensions { x, y } = self.dimensions;
        if version == 2
            && self.pixels.is_empty()
            && let Some(runs) = self.compressed_pixels.take_if(|runs| !runs.is_empty())
        {
            if !runs.len().is_multiple_of(3) {
                return Err(MapError::IncompleteRun);
            }
            for run in runs.as_chunks::<3>().0 {
                let (start, row, count) = (run[0], run[1], run[2]);
                if count == 0 {
                    continue;
                }
                let last = start
                    .checked_add(count - 1)
                    .ok_or(MapError::InvalidBounds)?;
                if start < x.min || last > x.max || row < y.min || row > y.max {
                    return Err(MapError::InvalidBounds);
                }
                *remaining = remaining
                    .checked_sub(count as usize)
                    .ok_or(MapError::TooLarge)?;
                self.pixels
                    .try_reserve(count as usize * 2)
                    .map_err(|_| MapError::TooLarge)?;
                for column in start..=last {
                    self.pixels.extend([column, row]);
                }
            }
        } else {
            if !self.pixels.len().is_multiple_of(2) {
                return Err(MapError::IncompletePoint);
            }
            *remaining = remaining
                .checked_sub(self.pixels.len() / 2)
                .ok_or(MapError::TooLarge)?;
            if self
                .pairs()
                .any(|(a, b)| a < x.min || a > x.max || b < y.min || b > y.max)
            {
                return Err(MapError::InvalidBounds);
            }
        }
        Ok(())
    }
}

/// Map entity discriminants in the frontend protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    /// Charging station.
    ChargerLocation,
    /// Robot icon with heading.
    RobotPosition,
    /// Navigation marker.
    GoToTarget,
    /// Object detection marker.
    Obstacle,
    /// Recorded route.
    Path,
    /// Planned route.
    PredictedPath,
    /// Restricted line.
    VirtualWall,
    /// Restricted quadrilateral.
    NoGoArea,
    /// Dry cleaning only.
    NoMopArea,
    /// Current cleaning rectangle.
    ActiveZone,
    /// Arbitrary polygon.
    Carpet,
    /// Doorway line.
    Threshold,
    /// Wavy line.
    Curtain,
    /// Oriented quadrilateral.
    Ramp,
    /// Newer entities are skipped like the frontend switch.
    #[serde(other)]
    Unknown,
}

/// Additional information for robot and obstacle icons.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct EntityMetadata {
    /// Heading in degrees.
    pub angle: Option<f64>,
    /// Object classifier output.
    pub label: Option<String>,
    /// Obstacle identifier.
    pub id: Option<String>,
}

/// Geometry in centimetres.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entity {
    /// Determines point count and paint order.
    #[serde(rename = "type")]
    pub kind: EntityKind,
    /// Alternating x and y values.
    pub points: Vec<f64>,
    /// Icon properties.
    #[serde(default)]
    pub meta_data: EntityMetadata,
}

impl Entity {
    /// Original coordinates before pixel conversion.
    pub fn coordinates(&self) -> impl Iterator<Item = Point> + '_ {
        self.points
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| Point::new(p[0], p[1]))
    }
}

/// Errors decoding and rendering a map snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    /// Invalid scale or map size.
    InvalidSize,
    /// A layer extent is inverted or excludes a pixel.
    InvalidBounds,
    /// Missing coordinate or insufficient entity geometry.
    IncompletePoint,
    /// Missing part of a compressed run.
    IncompleteRun,
    /// Raster or input exceeds available space.
    TooLarge,
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSize => "invalid map or pixel size",
            Self::InvalidBounds => "invalid layer bounds",
            Self::IncompletePoint => "incomplete map coordinates",
            Self::IncompleteRun => "incomplete compressed pixel run",
            Self::TooLarge => "map exceeds pixel or memory budget",
        })
    }
}
impl std::error::Error for MapError {}

/// Decoded geometry with cached room colors, reusable across redraws.
#[derive(Debug, Clone)]
pub struct PreparedMap {
    pub(crate) data: Map,
    pub(crate) colors: BTreeMap<String, usize>,
    pub(crate) bounds: render::Bounds,
    pub(crate) label_positions: std::sync::OnceLock<Vec<(usize, Point)>>,
}

impl Map {
    /// Expand version 2 runs, validate the geometry and color the rooms once per update.
    ///
    /// # Errors
    /// Rejects malformed geometry and snapshots over 16 megapixels (decoded or cropped).
    pub fn prepare(mut self) -> Result<PreparedMap, MapError> {
        if [self.size.x, self.size.y, self.pixel_size]
            .iter()
            .any(|n| !n.is_finite() || *n <= 0.)
        {
            return Err(MapError::InvalidSize);
        }
        let bounds = render::bounds(&self.layers)?;
        let mut remaining = MAX_PIXELS;
        for layer in &mut self.layers {
            layer.decode(self.meta_data.version, &mut remaining)?;
        }
        for entity in &self.entities {
            use EntityKind::*;
            let min = match entity.kind {
                ChargerLocation | RobotPosition | GoToTarget | Obstacle => 1,
                VirtualWall | Threshold | Curtain => 2,
                NoGoArea | NoMopArea | ActiveZone | Ramp => 4,
                _ => 0,
            };
            if !entity.points.len().is_multiple_of(2)
                || entity.points.len() < min * 2
                || entity.points.iter().any(|v| !v.is_finite())
            {
                return Err(MapError::IncompletePoint);
            }
        }
        let colors = render::color_graph(&self.layers, self.pixel_size)?;
        Ok(PreparedMap {
            data: self,
            colors,
            bounds,
            label_positions: Default::default(),
        })
    }
}

impl PreparedMap {
    /// Snapshot after preprocessing, including its update nonce.
    pub fn data(&self) -> &Map {
        &self.data
    }
    /// Decoded layers in original order.
    pub fn layers(&self) -> &[Layer] {
        &self.data.layers
    }
    /// Greedy palette index, defaulting to zero for unknown rooms.
    pub fn segment_color(&self, id: &str) -> usize {
        self.colors.get(id).copied().unwrap_or(0)
    }
    /// Quantize an entity or target position to map pixels.
    pub fn cm_to_pixels(&self, p: Point) -> Point {
        (p / self.data.pixel_size).floor()
    }
    /// Quantize a map position to whole centimetres.
    pub fn pixels_to_cm(&self, p: Point) -> Point {
        (p * self.data.pixel_size).floor()
    }
    /// Full backing layer size in map pixels.
    pub fn canvas_size(&self) -> Point {
        (self.data.size / self.data.pixel_size).round()
    }
}
