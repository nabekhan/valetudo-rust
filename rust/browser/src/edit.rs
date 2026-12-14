//! Geometry used by client-side map annotations and cleaning zones.

use crate::{Dpi, Point, Rect, Transform, geometry::round};

/// Test a line in screen coordinates. The hit box widens the stroke but stops at its ends.
pub fn line_hit([a, b]: [Point; 2], tap: Point, dpi: Dpi) -> bool {
    let direction = b - a;
    let length = a.distance(b);
    let padding = dpi.pixels(22.5);
    if length == 0. {
        return tap.y == a.y && (tap.x - a.x).abs() <= padding;
    }
    let relative = tap - a;
    let along = relative.dot(direction);
    let cross = relative.x * direction.y - relative.y * direction.x;
    (0.0..=direction.dot(direction)).contains(&along) && cross.abs() <= padding * length
}

/// Even-odd crossing test used for rotated ramp bodies.
pub fn polygon_hit(points: &[Point], tap: Point) -> bool {
    let Some(&last) = points.last() else {
        return false;
    };
    let mut previous = last;
    let mut inside = false;
    for &p in points {
        if (p.y > tap.y) != (previous.y > tap.y)
            && tap.x < (previous.x - p.x) * (tap.y - p.y) / (previous.y - p.y) + p.x
        {
            inside = !inside;
        }
        previous = p;
    }
    inside
}

/// Map delta from two screen points.
pub fn drag_delta(transform: Transform, last: Point, current: Point) -> Option<Point> {
    let inverse = transform.inverse()?;
    Some(inverse.apply(current) - inverse.apply(last))
}

/// Round a line's origin, length and acute angle, preserving its quadrant.
pub fn snap_line([start, mut end]: [Point; 2]) -> [Point; 2] {
    let start = start.round();
    if start.distance(end) < 1. {
        if start == end {
            end = end + Point::new(1., 1.);
        } else {
            let extend = |v: f64| if v == 0. { 0. } else { v.signum() };
            end = end + Point::new(extend(end.x - start.x), extend(end.y - start.y));
        }
    }
    let delta = end - start;
    let angle = delta.y.abs().atan2(delta.x.abs()).to_degrees();
    let snapped = (round(angle / 5.) * 5.).to_radians();
    let length = round(start.distance(end));
    let (s, c) = snapped.sin_cos();
    let offset = Point::new(
        (length * c).copysign(delta.x),
        (length * s).copysign(delta.y),
    );
    [start, start + offset]
}

impl Rect {
    /// Physical zone width and height in metres from individually rounded corners.
    pub fn metres(self, pixel_size: f64) -> Point {
        (self.max.round() - self.min.round()) * pixel_size / 100.
    }
    /// Resize a cleaning zone while retaining each dimension that would become too small.
    pub fn resize(&mut self, pointer: Point, delta: Point, pixel_size: f64) {
        let limit = self.min + Point::new(pixel_size, pixel_size);
        if pointer.x > limit.x && self.max.x + delta.x > limit.x {
            self.max.x += delta.x;
        }
        if pointer.y > limit.y && self.max.y + delta.y > limit.y {
            self.max.y += delta.y;
        }
    }
    /// Clockwise corners starting at the top left.
    pub fn corners(self) -> [Point; 4] {
        [
            self.min,
            Point::new(self.max.x, self.min.y),
            self.max,
            Point::new(self.min.x, self.max.y),
        ]
    }
}

/// Drag the bottom-right handle of a restricted quadrilateral.
pub fn resize_restriction(
    mut points: [Point; 4],
    pointer: Point,
    delta: Point,
    pixel_size: f64,
) -> [Point; 4] {
    let mut rect = Rect {
        min: points[0],
        max: Point::new(points[1].x, points[2].y),
    };
    let before = rect.max;
    rect.resize(pointer, delta, pixel_size);
    points[1].x = rect.max.x;
    points[2].x += rect.max.x - before.x;
    points[2].y = rect.max.y;
    points[3].y += rect.max.y - before.y;
    points
}

fn center([a, b, c, d]: [Point; 4]) -> Point {
    (a + b + c + d) / 4.
}

/// Rotate map corners by the change in screen pointer angle about their centroid.
pub fn rotate_ramp(
    points: [Point; 4],
    transform: Transform,
    last: Point,
    current: Point,
) -> [Point; 4] {
    let middle = center(points);
    let screen = transform.apply(middle);
    let angle = (current - screen).angle() - (last - screen).angle();
    points.map(|p| middle + (p - middle).rotated(angle))
}

/// Project the map pointer onto the ramp axes and maintain five pixels per edge.
pub fn resize_ramp(points: [Point; 4], pointer: Point) -> [Point; 4] {
    let [a, b, _, d] = points;
    let width = a.distance(b);
    if width < 0.001 {
        return points;
    }
    let u = (b - a) / width;
    let height = a.distance(d);
    let v = if height < 0.001 {
        Point::new(-u.y, u.x)
    } else {
        (d - a) / height
    };
    let delta = pointer - a;
    let w = u * delta.dot(u).max(5.);
    let h = v * delta.dot(v).max(5.);
    [a, a + w, a + w + h, a + h]
}

/// Snap the ramp's mean edge lengths, unrotated top-left corner and orientation.
pub fn snap_ramp(points: [Point; 4]) -> [Point; 4] {
    let [a, b, c, d] = points;
    let half = Point::new(
        round((a.distance(b) + c.distance(d)) / 2.),
        round((a.distance(d) + c.distance(b)) / 2.),
    ) / 2.;
    let angle = (round((b - a).angle().to_degrees() / 5.) * 5.).to_radians();
    let middle = (center(points) - half).round() + half;
    Rect::new(half * -1., half)
        .corners()
        .map(|p| middle + p.rotated(angle))
}

/// Wavy curtain polyline in screen space, fading smoothly at both ends.
pub fn curtain([start, end]: [Point; 2], scale: f64, dpi: Dpi) -> impl Iterator<Item = Point> {
    let length = start.distance(end);
    let angle = (end - start).angle();
    let wavelength = 6. * scale;
    let step = dpi.pixels(2.).max(1.);
    let count = (length / step).floor() as usize;
    (0..=count)
        .map(move |i| {
            let x = i as f64 * step;
            let t = (x.min(length - x) / (wavelength * 0.35)).clamp(0., 1.);
            let y = (x / wavelength * std::f64::consts::TAU).sin() * scale * t * t * (3. - 2. * t);
            start + Point::new(x, y).rotated(angle)
        })
        .chain(std::iter::once(end))
}

/// Eight parallel grooves inside a one-map-pixel wide threshold.
pub fn threshold_grooves([start, end]: [Point; 2], scale: f64) -> [[Point; 2]; 8] {
    let angle = (end - start).angle();
    std::array::from_fn(|i| {
        let offset = Point::new(0., -scale / 2. + scale / 9. * (i + 1) as f64).rotated(angle);
        [start + offset, end + offset]
    })
}

/// Editable geometry in map pixels. The caller owns selection and pointer state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// Cleaning zone.
    Zone(Rect),
    /// Cutting line, wall, curtain or threshold.
    Line([Point; 2]),
    /// No-go or no-mop area.
    Restriction([Point; 4]),
    /// Rotatable ramp.
    Ramp([Point; 4]),
}

/// Intrinsic image sizes in CSS pixels for the active object's handles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Handles {
    /// Delete icon.
    pub delete: Point,
    /// Resize or endpoint icon.
    pub resize: Point,
    /// Rotation icon, only used for ramps.
    pub rotate: Point,
}

/// Tap interception, leaving selection and deletion to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// Activate the object.
    Body,
    /// Delete the active object.
    Delete,
    /// Consume a tap on the active ramp's rotate or scale handle.
    Handle,
    /// Deselect if active, then propagate to other objects.
    Outside,
}

/// Drag operation selected by the active object's handle or body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drag {
    /// Translate the object.
    Move,
    /// Resize the object or move the line endpoint.
    Resize,
    /// Rotate around the ramp's centroid.
    Rotate,
}

impl Dpi {
    /// Screen-space hit box including the original second DPI adjustment to padding.
    pub fn control_box(self, center: Point, intrinsic: Point, scale: f64) -> Rect {
        let size = self.control_size(intrinsic, scale);
        self.hit_box(center, size.x.max(size.y) / 2.)
    }
}

impl Shape {
    fn anchors(self) -> (Point, Point, Option<Point>) {
        match self {
            Self::Zone(r) => (r.min, r.max, None),
            Self::Line([a, b]) => (a, b, None),
            Self::Restriction([a, _, c, _]) => (a, c, None),
            Self::Ramp([a, b, c, _]) => (a, c, Some(b)),
        }
    }

    fn body_hit(self, transform: Transform, dpi: Dpi, p: Point) -> bool {
        match self {
            Self::Line(line) => line_hit(line.map(|q| transform.apply(q)), p, dpi),
            Self::Ramp(points) => polygon_hit(&points.map(|q| transform.apply(q)), p),
            _ => {
                let (a, b, _) = self.anchors();
                Rect {
                    min: transform.apply(a),
                    max: transform.apply(b),
                }
                .contains(p)
            }
        }
    }

    /// Pass handle dimensions only for the active object. Delete takes precedence.
    pub fn tap(self, transform: Transform, dpi: Dpi, p: Point, active: Option<Handles>) -> Tap {
        if let Some(handles) = active {
            let (a, b, rotate) = self.anchors();
            let hit = |anchor, size| {
                dpi.control_box(transform.apply(anchor), size, transform.tracked_scale().x)
                    .contains(p)
            };
            if hit(a, handles.delete) {
                return Tap::Delete;
            }
            if let Some(c) = rotate
                && (hit(c, handles.rotate) || hit(b, handles.resize))
            {
                return Tap::Handle;
            }
        }
        if self.body_hit(transform, dpi, p) {
            Tap::Body
        } else {
            Tap::Outside
        }
    }

    /// Resolve an active object's drag using the previous screen point.
    /// Keep resize and rotation captured until release, as in the frontend.
    pub fn drag_target(
        self,
        transform: Transform,
        dpi: Dpi,
        last: Point,
        handles: Handles,
    ) -> Option<Drag> {
        let (_, b, rotate) = self.anchors();
        let hit = |anchor, size| {
            dpi.control_box(transform.apply(anchor), size, transform.tracked_scale().x)
                .contains(last)
        };
        if hit(b, handles.resize) {
            Some(Drag::Resize)
        } else if rotate.is_some_and(|c| hit(c, handles.rotate)) {
            Some(Drag::Rotate)
        } else {
            self.body_hit(transform, dpi, last).then_some(Drag::Move)
        }
    }

    /// Apply one screen-space drag increment. Invalid transforms and operations return None.
    pub fn drag(
        self,
        mode: Drag,
        transform: Transform,
        last: Point,
        current: Point,
        pixel_size: f64,
    ) -> Option<Self> {
        let inverse = transform.inverse()?;
        let pointer = inverse.apply(current);
        let delta = pointer - inverse.apply(last);
        let shift = |p: Point| p + delta;
        Some(match (mode, self) {
            (Drag::Move, Self::Zone(r)) => Self::Zone(Rect {
                min: shift(r.min),
                max: shift(r.max),
            }),
            (Drag::Move, Self::Line(line)) => Self::Line(line.map(shift)),
            (Drag::Move, Self::Restriction(points)) => Self::Restriction(points.map(shift)),
            (Drag::Move, Self::Ramp(points)) => Self::Ramp(points.map(shift)),
            (Drag::Resize, Self::Zone(mut r)) => {
                r.resize(pointer, delta, pixel_size);
                Self::Zone(r)
            }
            (Drag::Resize, Self::Line([a, b])) => Self::Line([a, shift(b)]),
            (Drag::Resize, Self::Restriction(points)) => {
                Self::Restriction(resize_restriction(points, pointer, delta, pixel_size))
            }
            (Drag::Resize, Self::Ramp(points)) => Self::Ramp(resize_ramp(points, pointer)),
            (Drag::Rotate, Self::Ramp(points)) => {
                Self::Ramp(rotate_ramp(points, transform, last, current))
            }
            (Drag::Rotate, _) => return None,
        })
    }

    /// Post-process coordinates on release.
    #[must_use]
    pub fn snap(self) -> Self {
        match self {
            Self::Zone(r) => Self::Zone(Rect::new(r.min.round(), r.max.round())),
            Self::Line(line) => Self::Line(snap_line(line)),
            Self::Restriction(points) => Self::Restriction(points.map(Point::round)),
            Self::Ramp(points) => Self::Ramp(snap_ramp(points)),
        }
    }
}

impl crate::PreparedMap {
    /// Initial editable objects in source order. The caller can retain them across updates.
    pub fn editable(
        &self,
        view: crate::View,
    ) -> impl Iterator<Item = (crate::EntityKind, Shape)> + '_ {
        use crate::{EntityKind::*, View};
        self.data.entities.iter().filter_map(move |e| {
            let mut points = e.coordinates().map(|p| self.cm_to_pixels(p));
            let shape = match (view, e.kind) {
                (View::Restrictions, VirtualWall) | (View::Annotations, Threshold | Curtain) => {
                    Shape::Line([points.next()?, points.next()?])
                }
                (View::Restrictions, NoGoArea | NoMopArea) | (View::Annotations, Ramp) => {
                    let corners = [
                        points.next()?,
                        points.next()?,
                        points.next()?,
                        points.next()?,
                    ];
                    if e.kind == Ramp {
                        Shape::Ramp(corners)
                    } else {
                        Shape::Restriction(corners)
                    }
                }
                _ => return None,
            };
            Some((e.kind, shape))
        })
    }
}
