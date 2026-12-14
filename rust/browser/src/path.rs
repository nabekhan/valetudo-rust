//! SVG route layers and polyline reduction for live, coverage and restriction views.

use crate::{EntityKind, Palette, Point, PreparedMap};
use std::fmt::Write;

/// Route passes used by the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStyle {
    /// Half-pixel track with dashed predictions.
    Normal,
    /// Five-pixel coverage underlay, recorded points only.
    Coverage,
    /// Half-opacity track in the restriction editor.
    Restrictions,
}

/// Select the frontend's radial prefilter or the full Douglas-Peucker pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    /// Discard short successive steps before measuring deviation.
    Fast,
    /// Consider every input vertex.
    Highest,
}

// Algorithm follows Valetudo's simplify_js.ts, adapted from Simplify.js
// (c) 2017 Vladimir Agafonkin, BSD-2-Clause. See THIRD_PARTY.md.
fn squared_distance(a: Point, b: Point) -> f64 {
    let d = a - b;
    d.dot(d)
}

fn squared_segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let d = b - a;
    let t = (p - a).dot(d) / d.dot(d);
    let nearest = if t > 1. {
        b
    } else if t > 0. {
        a + d * t
    } else {
        a
    };
    squared_distance(p, nearest)
}

/// Simplify in the original coordinate space, retaining endpoints and source order.
pub fn simplify(points: &[Point], tolerance: f64, quality: Quality) -> Vec<Point> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let limit = tolerance * tolerance;
    let mut filtered = Vec::new();
    let points = if quality == Quality::Fast {
        filtered.push(points[0]);
        for pair in points.windows(2) {
            if squared_distance(pair[0], pair[1]) > limit {
                filtered.push(pair[1]);
            }
        }
        if filtered.last() != points.last() {
            filtered.push(points[points.len() - 1]);
        }
        &filtered[..]
    } else {
        points
    };

    // Explicit ranges keep long routes off the limited wasm call stack.
    let last = points.len() - 1;
    let mut ranges = vec![(0, last)];
    let mut result = vec![points[0]];
    while let Some((start, end)) = ranges.pop() {
        let mut farthest = None;
        let mut max = limit;
        for i in start + 1..end {
            let distance = squared_segment_distance(points[i], points[start], points[end]);
            if distance > max {
                max = distance;
                farthest = Some(i);
            }
        }
        if let Some(i) = farthest {
            ranges.push((i, end));
            ranges.push((start, i));
        } else {
            result.push(points[end]);
        }
    }
    result
}

impl PreparedMap {
    /// Generate SVG markup for one route pass, absent when no paths match.
    pub fn path_svg(&self, palette: Palette, style: PathStyle) -> Option<String> {
        let size = self.data.size;
        let (w, h) = (size.x, size.y);
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
        );
        let stroke = match palette {
            Palette::Light => "#ffffff",
            Palette::Dark => "#000000",
        };
        let (width, opacity) = match style {
            PathStyle::Normal => (0.5, 1.),
            PathStyle::Coverage => (5., 1.),
            PathStyle::Restrictions => (0.5, 0.5),
        };
        let mut any = false;
        for kind in [EntityKind::Path, EntityKind::PredictedPath] {
            let predicted = kind == EntityKind::PredictedPath;
            if predicted && style != PathStyle::Normal {
                break;
            }
            let mut paths = self
                .data
                .entities
                .iter()
                .filter(|e| e.kind == kind)
                .peekable();
            if paths.peek().is_none() {
                continue;
            }
            any = true;
            svg.push_str("<path d=\"");
            for entity in paths {
                let points: Vec<_> = entity.coordinates().collect();
                for (i, point) in simplify(&points, 0.8, Quality::Fast)
                    .into_iter()
                    .enumerate()
                {
                    let command = if i == 0 { 'M' } else { 'L' };
                    let p = point / self.data.pixel_size;
                    let _ = write!(svg, "{command} {} {} ", p.x, p.y);
                }
            }
            let _ = write!(
                svg,
                r#"" fill="none" stroke="{stroke}" stroke-width="{width}" stroke-opacity="{opacity}" stroke-linecap="round" stroke-linejoin="round""#
            );
            if predicted {
                svg.push_str(" stroke-dasharray=\"1,1\"");
            }
            svg.push_str("/>");
        }
        svg.push_str("</svg>");
        any.then_some(svg)
    }

    /// Percent-encoded SVG source for an image element.
    pub fn path_data_url(&self, palette: Palette, style: PathStyle) -> Option<String> {
        let svg = self.path_svg(palette, style)?;
        let mut url = String::from("data:image/svg+xml;charset=utf-8,");
        for byte in svg.bytes() {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                url.push(char::from(byte));
            } else {
                let _ = write!(url, "%{byte:02X}");
            }
        }
        Some(url)
    }
}

impl crate::View {
    /// Stack route images in the same order as the view's drawable components.
    pub fn path_styles(self) -> &'static [PathStyle] {
        match self {
            Self::Live => &[PathStyle::Normal],
            Self::Coverage => &[PathStyle::Coverage, PathStyle::Normal],
            Self::Restrictions => &[PathStyle::Restrictions],
            Self::Segments | Self::Annotations => &[],
        }
    }
}
