use crate::PreparedMap;
use serde::Deserialize;
use std::ops::{Add, Div, Mul, Sub};

/// Round halfway values toward positive infinity, as in JavaScript.
pub(crate) fn round(n: f64) -> f64 {
    let lower = n.floor();
    if n - lower >= 0.5 { lower + 1. } else { lower }
}

/// A position, displacement or size in the units specified by the caller.
#[derive(Debug, Default, Clone, Copy, PartialEq, Deserialize)]
pub struct Point {
    /// Horizontal component, positive rightward.
    pub x: f64,
    /// Vertical component, positive downward.
    pub y: f64,
}
impl Point {
    /// Create a position.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    /// Euclidean distance.
    pub fn distance(self, other: Self) -> f64 {
        (self.x - other.x).hypot(self.y - other.y)
    }
    /// Quantize both coordinates as with Math.round.
    #[must_use]
    pub fn round(self) -> Self {
        Self::new(round(self.x), round(self.y))
    }
    pub(crate) fn floor(self) -> Self {
        Self::new(self.x.floor(), self.y.floor())
    }
    pub(crate) fn dot(self, rhs: Self) -> f64 {
        self.x * rhs.x + self.y * rhs.y
    }
    pub(crate) fn angle(self) -> f64 {
        self.y.atan2(self.x)
    }
    pub(crate) fn rotated(self, radians: f64) -> Self {
        let (s, c) = radians.sin_cos();
        Self::new(self.x * c - self.y * s, self.x * s + self.y * c)
    }
}
impl Add for Point {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}
impl Sub for Point {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}
impl Mul<f64> for Point {
    type Output = Self;
    fn mul(self, rhs: f64) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}
impl Div<f64> for Point {
    type Output = Self;
    fn div(self, rhs: f64) -> Self {
        Self::new(self.x / rhs, self.y / rhs)
    }
}

/// Inclusive screen hit box or map selection rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// Minimum coordinates.
    pub min: Point,
    /// Maximum coordinates.
    pub max: Point,
}
impl Rect {
    /// Normalize two opposite corners.
    pub fn new(a: Point, b: Point) -> Self {
        Self {
            min: Point::new(a.x.min(b.x), a.y.min(b.y)),
            max: Point::new(a.x.max(b.x), a.y.max(b.y)),
        }
    }
    /// Include points on the boundary.
    pub fn contains(self, p: Point) -> bool {
        (self.min.x..=self.max.x).contains(&p.x) && (self.min.y..=self.max.y).contains(&p.y)
    }
}

/// Browser-supplied scaling policy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dpi {
    /// Safari path, retaining fractional CSS coordinates.
    Unscaled,
    /// Multiply by the positive device pixel ratio and round.
    Device(f64),
}
impl Dpi {
    /// Convert a CSS distance to the canvas backing scale.
    pub fn pixels(self, value: f64) -> f64 {
        match self {
            Self::Unscaled => value,
            Self::Device(ratio) => round(value * ratio),
        }
    }
    /// Convert client coordinates relative to the canvas bounding rectangle.
    pub fn relative(self, client: Point, origin: Point) -> Point {
        Point::new(
            self.pixels(client.x - origin.x),
            self.pixels(client.y - origin.y),
        )
    }
    /// Inclusive touch target around a canvas position.
    pub fn hit_box(self, center: Point, padding: f64) -> Rect {
        let d = Point::new(1., 1.) * self.pixels(padding);
        Rect {
            min: center - d,
            max: center + d,
        }
    }
    /// Scale an editor control and cap it at 70 CSS pixels.
    pub fn control_size(self, intrinsic: Point, scale: f64) -> Point {
        let size = |v| (self.pixels(v) * (scale / self.pixels(5.5))).min(self.pixels(70.));
        Point::new(size(intrinsic.x), size(intrinsic.y))
    }
    /// Only zoomed-in obstacles intercept a tap.
    pub fn obstacle_hit(
        self,
        position: Point,
        intrinsic_width: f64,
        scale: f64,
        tap: Point,
    ) -> bool {
        let width = self.pixels(intrinsic_width) / (self.pixels(8.) / scale);
        scale >= self.pixels(6.) && self.hit_box(position, width / 2.).contains(tap)
    }
    /// Clamp the incremental factor only in the direction of travel.
    pub fn clamp_zoom(self, current: f64, factor: f64) -> f64 {
        let min = self.pixels(0.4).max(0.4);
        let max = self.pixels(150.).min(180.);
        if factor * current < min && factor < 1. {
            min / current
        } else if factor * current > max && factor > 1. {
            max / current
        } else {
            factor
        }
    }
}

/// Affine matrix in HTML canvas order (a, b, c, d, e, f), mapping pixels to screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform(pub [f64; 6]);
impl Default for Transform {
    fn default() -> Self {
        Self([1., 0., 0., 1., 0., 0.])
    }
}
impl Transform {
    /// Apply the current matrix to a point.
    pub fn apply(self, p: Point) -> Point {
        let [a, b, c, d, e, f] = self.0;
        Point::new(a * p.x + c * p.y + e, b * p.x + d * p.y + f)
    }
    /// Postmultiply in the order used by canvas transform calls.
    #[must_use]
    pub fn multiply(self, rhs: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let [g, h, i, j, k, l] = rhs.0;
        Self([
            a * g + c * h,
            b * g + d * h,
            a * i + c * j,
            b * i + d * j,
            a * k + c * l + e,
            b * k + d * l + f,
        ])
    }
    /// Postmultiply by a translation in local units.
    #[must_use]
    pub fn translate(self, p: Point) -> Self {
        self.multiply(Self([1., 0., 0., 1., p.x, p.y]))
    }
    /// Postmultiply by independent x and y scale factors.
    #[must_use]
    pub fn scale(self, x: f64, y: f64) -> Self {
        self.multiply(Self([x, 0., 0., y, 0., 0.]))
    }
    /// Postmultiply by a rotation in radians.
    #[must_use]
    pub fn rotate(self, radians: f64) -> Self {
        let (s, c) = radians.sin_cos();
        self.multiply(Self([c, s, -s, c, 0., 0.]))
    }
    /// Inverse for screen taps and drag deltas, absent for singular matrices.
    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if det == 0. || !det.is_finite() {
            return None;
        }
        let result = [d, -b, -c, a, c * f - d * e, b * e - a * f].map(|n| n / det);
        result.iter().all(|n| n.is_finite()).then_some(Self(result))
    }
    /// Scale values including the tracking wrapper's historical b + b term.
    pub fn tracked_scale(self) -> Point {
        let [a, b, c, d, _, _] = self.0;
        Point::new((a * a + b + b).sqrt(), (c * c + d * d).sqrt())
    }
    /// Move a previously captured map anchor to the current canvas pointer.
    pub fn pan(self, anchor: Point, pointer: Point) -> Option<Self> {
        Some(self.translate(self.inverse()?.apply(pointer) - anchor))
    }
    /// Apply a scale increment around a fixed canvas point.
    pub fn zoom(self, focus: Point, factor: f64, dpi: Dpi) -> Option<Self> {
        let factor = dpi.clamp_zoom(self.tracked_scale().x, factor);
        if !factor.is_finite() || factor <= 0. {
            return None;
        }
        let at = self.inverse()?.apply(focus);
        Some(self.translate(at).scale(factor, factor).translate(at * -1.))
    }
    /// Wheel event with CSS offset and deltaY from the browser.
    pub fn wheel(self, offset: Point, delta_y: f64, dpi: Dpi) -> Option<Self> {
        let scaled = delta_y * (0.25 / 100.);
        let factor = if delta_y < 0. {
            1. / (1. + scaled)
        } else {
            1. - scaled
        };
        self.zoom(dpi.relative(offset, Point::default()), factor, dpi)
    }
    /// Zoom and pan to a pinch midpoint, preserving the initial map anchor.
    /// Use successive finger distances for the ratio and canvas units for the midpoint.
    pub fn pinch(self, anchor: Point, midpoint: Point, ratio: f64, dpi: Dpi) -> Option<Self> {
        self.zoom(midpoint, ratio, dpi)?.pan(anchor, midpoint)
    }
}
impl PreparedMap {
    /// Fit the visible layer extents to the backing canvas with 10% padding.
    /// Empty and single-pixel maps have no unique initial scale.
    pub fn fit(&self, canvas: Point) -> Option<Transform> {
        let mut min = self.data.size / self.data.pixel_size;
        let mut max = Point::default();
        for layer in self.layers() {
            let d = layer.dimensions;
            min.x = min.x.min(d.x.min.into());
            min.y = min.y.min(d.y.min.into());
            max.x = max.x.max(d.x.max.into());
            max.y = max.y.max(d.y.max.into());
        }
        let span = max - min;
        let scale = (canvas.x / (span.x * 1.1)).min(canvas.y / (span.y * 1.1));
        if self.layers().is_empty() || scale <= 0. || !scale.is_finite() {
            return None;
        }
        Some(
            Transform::default()
                .translate((canvas - span * scale) / 2.)
                .scale(scale, scale)
                .translate(min * -1.),
        )
    }
}
