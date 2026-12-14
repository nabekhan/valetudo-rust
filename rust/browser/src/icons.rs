//! Screen placement and image-resolution choices for canvas markers.
use crate::{Dpi, EntityKind, Label, Overlay, Point, Transform};

/// Which image source to use for a scaled icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    /// Draw the original SVG directly.
    Vector,
    /// Use a cached raster of this size.
    Raster(Point),
}

/// Different platform limits for large gradient SVGs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Allow direct drawing above the largest tier.
    Desktop,
    /// Cap the long side at 1024 pixels.
    Mobile,
}

/// Choose the next power-of-two tier and preserve the source aspect ratio.
pub fn source(natural: Point, requested: Point, platform: Platform) -> Source {
    let longest = requested.x.max(requested.y);
    if longest > 1024. && platform == Platform::Desktop {
        return Source::Vector;
    }
    let tier = 2f64.powf(longest.log2().ceil()).clamp(8., 1024.);
    let aspect = natural.x / natural.y;
    let size = if natural.x >= natural.y {
        Point::new(tier, crate::geometry::round(tier / aspect))
    } else {
        Point::new(crate::geometry::round(tier * aspect), tier)
    };
    Source::Raster(size)
}

/// Ready-to-draw marker geometry, in backing canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Icon {
    /// Maps the image's top-left local origin to the canvas, including rotation.
    pub transform: Transform,
    /// Target drawing dimensions.
    pub size: Point,
    /// Ideal dimensions before rounding the robot rotation canvas to whole pixels.
    pub source_size: Point,
    /// Bottom baseline of the selection ordinal, if applicable.
    pub ordinal: Option<Point>,
    /// Top of the label pill, if applicable.
    pub caption: Option<Point>,
}

impl Overlay<'_> {
    /// Position a marker using the supplied image's CSS dimensions.
    /// Returns None for non-marker structures or a subpixel robot.
    pub fn icon(&self, view: Transform, dpi: Dpi, intrinsic: Point) -> Option<Icon> {
        use EntityKind::*;
        let scale = view.tracked_scale().x;
        let scaled =
            |divisor| dpi.relative(intrinsic, Point::default()) / (dpi.pixels(divisor) / scale);
        let mut source_size = None;
        let mut ordinal = None;
        let mut caption = None;
        let (at, size, angle, anchor) = match self {
            Self::Label(label) => {
                let at = view.apply(label.position);
                let size = dpi.relative(intrinsic, Point::default()) * (scale / dpi.pixels(4.));
                let anchor = Point::new(size.x / 2., size.y / 3. * 2.);
                let (above, below, angle) = if label.metadata.active {
                    (size.y - anchor.y, anchor.y, std::f64::consts::PI)
                } else {
                    (anchor.y, size.y - anchor.y, 0.)
                };
                ordinal = Some(Point::new(at.x, at.y - above - scale));
                caption = Some(Point::new(at.x, at.y + below + 0.75 * scale));
                (at, size, angle, anchor)
            }
            Self::Entity {
                kind,
                points,
                metadata,
            } => {
                let at = view.apply(*points.first()?);
                match kind {
                    RobotPosition => {
                        let size = scaled(4.5);
                        if size.x < 1. || size.y < 1. {
                            return None;
                        }
                        source_size = Some(size);
                        let size = size.round();
                        (
                            at,
                            size,
                            metadata.angle.unwrap_or_default().to_radians(),
                            size / 2.,
                        )
                    }
                    ChargerLocation => {
                        let size = scaled(4.5);
                        (at, size, 0., size / 2.)
                    }
                    GoToTarget => {
                        let size = scaled(7.);
                        (at, size, 0., Point::new(size.x / 2., size.y))
                    }
                    Obstacle => {
                        let size = scaled(8.);
                        if scale >= dpi.pixels(28.)
                            && metadata.label.as_deref().is_some_and(|s| !s.is_empty())
                        {
                            caption = Some(Point::new(at.x, at.y + size.y / 2. + 0.25 * scale));
                        }
                        (at, size, 0., size / 2.)
                    }
                    _ => return None,
                }
            }
        };
        let transform = Transform::default()
            .translate(at)
            .rotate(angle)
            .translate(anchor * -1.);
        Some(Icon {
            transform,
            size,
            source_size: source_size.unwrap_or(size),
            ordinal,
            caption,
        })
    }
}

impl Label<'_> {
    /// Shorten the room name to the zoom-dependent UTF-16 budget.
    pub fn display_name(&self, scale: f64) -> Option<String> {
        let name = self.metadata.name.as_deref().filter(|s| !s.is_empty())?;
        let limit = (3. * scale).min(48.) as usize;
        if name.encode_utf16().count() <= limit {
            return Some(name.to_owned());
        }
        let prefix: Vec<_> = name.encode_utf16().take(limit.saturating_sub(3)).collect();
        Some(String::from_utf16_lossy(&prefix) + "...")
    }
}
