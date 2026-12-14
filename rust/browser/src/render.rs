use crate::{Layer, LayerKind, MapError, Palette, Point, PreparedMap, map::MAX_PIXELS};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Bounds {
    left: u32,
    top: u32,
    width: usize,
    height: usize,
}

pub(crate) fn bounds(layers: &[Layer]) -> Result<Bounds, MapError> {
    if layers.is_empty() {
        return Ok(Bounds::default());
    }
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for layer in layers {
        let d = layer.dimensions;
        if d.x.max < d.x.min || d.y.max < d.y.min {
            return Err(MapError::InvalidBounds);
        }
        left = left.min(d.x.min);
        top = top.min(d.y.min);
        right = right.max(d.x.max);
        bottom = bottom.max(d.y.max);
    }
    let span = |min, max| {
        usize::try_from(u64::from(max) - u64::from(min) + 1).map_err(|_| MapError::TooLarge)
    };
    let width = span(left, right)?;
    let height = span(top, bottom)?;
    if width > MAX_PIXELS / height {
        return Err(MapError::TooLarge);
    }
    Ok(Bounds {
        left,
        top,
        width,
        height,
    })
}

fn zeroed<T: Default + Clone>(length: usize) -> Result<Vec<T>, MapError> {
    let mut result = Vec::new();
    result
        .try_reserve_exact(length)
        .map_err(|_| MapError::TooLarge)?;
    result.resize(length, T::default());
    Ok(result)
}

pub(crate) fn color_graph(
    layers: &[Layer],
    pixel_size: f64,
) -> Result<BTreeMap<String, usize>, MapError> {
    let segments = || layers.iter().filter(|l| l.kind == LayerKind::Segment);
    // Sampling starts at the smallest actual segment coordinates, not the raster origin.
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    let mut vertices = Vec::new();
    for layer in segments() {
        if let Some(id) = layer.meta_data.segment_id.as_deref() {
            vertices.push(id);
        }
        for (x, y) in layer.pairs() {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
    }
    if vertices.is_empty() || left > right || top > bottom {
        return Ok(vertices.into_iter().map(|id| (id.to_owned(), 0)).collect());
    }
    // Store only sampled cells. Using the last layer per ID matches vertexLookup.
    let step = ((30. / pixel_size).floor() as u32).max(1);
    let width = ((right - left) / step) as usize + 1;
    let height = ((bottom - top) / step) as usize + 1;
    let mut grid = zeroed::<u32>(width * height)?;
    let indices: BTreeMap<_, _> = vertices
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect();
    for layer in segments() {
        let Some(id) = layer.meta_data.segment_id.as_deref() else {
            continue;
        };
        let index = u32::try_from(indices[id] + 1).map_err(|_| MapError::TooLarge)?;
        for (x, y) in layer.pairs() {
            let (dx, dy) = (x - left, y - top);
            if dx.is_multiple_of(step) && dy.is_multiple_of(step) {
                grid[(dy / step) as usize * width + (dx / step) as usize] = index;
            }
        }
    }
    // A single scan retains the previous visible segment on both axes across gaps.
    let mut edges = vec![BTreeSet::new(); vertices.len()];
    let mut columns = zeroed::<u32>(width)?;
    for row in grid.chunks_exact(width) {
        let mut previous = 0;
        for (&cell, above) in row.iter().zip(&mut columns) {
            if cell == 0 {
                continue;
            }
            let i = cell as usize - 1;
            for neighbor in [previous, *above] {
                if neighbor != 0 && neighbor != cell {
                    let j = neighbor as usize - 1;
                    edges[i].insert(j);
                    edges[j].insert(i);
                }
            }
            previous = cell;
            *above = cell;
        }
    }
    let mut order: Vec<_> = (0..vertices.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(edges[i].len()));
    let mut colors = vec![None; vertices.len()];
    for i in order {
        let used: BTreeSet<_> = edges[i].iter().filter_map(|&j| colors[j]).collect();
        colors[i] = (0..=used.len()).find(|n| !used.contains(n));
    }
    Ok(vertices
        .into_iter()
        .zip(colors)
        .map(|(id, c)| (id.to_owned(), c.unwrap_or(0)))
        .collect())
}

/// Cropped image and hit map ready for a canvas or worker transfer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Canvas x offset in map pixels.
    pub left: u32,
    /// Canvas y offset in map pixels.
    pub top: u32,
    /// Pixels per row.
    pub width: usize,
    /// Number of rows.
    pub height: usize,
    /// Row-major RGBA8 pixels with transparent holes.
    pub rgba: Vec<u8>,
    /// One-based segment indices, zero for background.
    pub lookup: Vec<u8>,
    /// Room IDs indexed by lookup value minus one.
    pub ids: Vec<String>,
}
impl PreparedMap {
    /// Draw in stable floor, room, wall order and overlay the hit map in lockstep.
    ///
    /// # Errors
    /// Returns an error if the requested buffers cannot be allocated.
    pub fn render(&self, palette: Palette, selected: &[String]) -> Result<Frame, MapError> {
        let Bounds {
            left,
            top,
            width,
            height,
        } = self.bounds;
        let mut rgba = zeroed(width * height * 4)?;
        let mut lookup = zeroed(width * height)?;
        let mut ids = Vec::new();
        for kind in [LayerKind::Floor, LayerKind::Segment, LayerKind::Wall] {
            for layer in self.layers().iter().filter(|l| l.kind == kind) {
                let meta = &layer.meta_data;
                let id = meta.segment_id.as_deref().unwrap_or_default();
                let colors = palette
                    .fill(kind, self.segment_color(id), id, selected)
                    .map(crate::Rgb::rgba);
                let key = if id.is_empty() {
                    0
                } else {
                    ids.push(id.to_owned());
                    // Uint8ClampedArray saturates if there are more than 255 IDs.
                    u8::try_from(ids.len()).unwrap_or(u8::MAX)
                };
                for (x, y) in layer.pairs() {
                    let offset = (y - top) as usize * width + (x - left) as usize;
                    let color = colors[usize::from(meta.material.accent(x, y))];
                    rgba[offset * 4..offset * 4 + 4].copy_from_slice(&color);
                    lookup[offset] = key;
                }
            }
        }
        Ok(Frame {
            left,
            top,
            width,
            height,
            rgba,
            lookup,
            ids,
        })
    }
}

impl Frame {
    /// Look up a tap in absolute map pixels after inverting the screen transform.
    pub fn segment_at(&self, p: Point) -> Option<&str> {
        let x = p.x - f64::from(self.left);
        let y = p.y - f64::from(self.top);
        if !(0.0..=self.width as f64).contains(&x) || !(0.0..=self.height as f64).contains(&y) {
            return None;
        }
        // Inclusive guard before rounding reproduces the frontend's right-edge wrap.
        let offset = (y.round() as usize)
            .checked_mul(self.width)?
            .checked_add(x.round() as usize)?;
        let key = self.lookup.get(offset)?.checked_sub(1)?;
        self.ids.get(usize::from(key)).map(String::as_str)
    }
}
