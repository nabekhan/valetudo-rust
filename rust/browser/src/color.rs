use crate::LayerKind;
use serde::Deserialize;

/// Map palette independent of the surrounding UI theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Palette {
    /// Bright room fills and white routes.
    Light,
    /// Muted room fills and black routes.
    Dark,
}

/// Opaque red, green and blue channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Apply the frontend percentage adjustment with per-channel clipping and rounding.
    #[must_use]
    pub fn brightness(self, percent: f64) -> Self {
        let multiplier = (100. + percent) / 100.;
        let adjust = |v: u8| (f64::from(v) * multiplier).clamp(0., 255.).round() as u8;
        Self(adjust(self.0), adjust(self.1), adjust(self.2))
    }
    pub(crate) fn rgba(self) -> [u8; 4] {
        [self.0, self.1, self.2, 255]
    }
}

// frontend/src/colors.ts in solver order, followed by the floor and wall.
const LIGHT: [Rgb; 7] = [
    Rgb(25, 161, 161),
    Rgb(122, 192, 55),
    Rgb(223, 86, 24),
    Rgb(247, 200, 65),
    Rgb(153, 102, 204),
    Rgb(0, 118, 255),
    Rgb(51, 51, 51),
];
const DARK: [Rgb; 7] = [
    Rgb(20, 129, 129),
    Rgb(98, 154, 44),
    Rgb(178, 69, 19),
    Rgb(198, 160, 52),
    Rgb(122, 82, 163),
    Rgb(0, 94, 204),
    Rgb(51, 51, 51),
];

impl Palette {
    /// Return the solid and accent colors in that order. Pass the selected IDs on every draw.
    pub fn fill(self, kind: LayerKind, index: usize, id: &str, selected: &[String]) -> [Rgb; 2] {
        let slot = match kind {
            LayerKind::Floor => 5,
            LayerKind::Wall => 6,
            LayerKind::Segment => index.min(4),
        };
        let background = !selected.is_empty()
            && !(kind == LayerKind::Segment && selected.iter().any(|s| s == id));
        let wall = kind == LayerKind::Wall;
        let light = LIGHT[slot];
        // The original dark palette derives background and room accents from light colors.
        let (solid, accent) = match (self, background) {
            (Self::Light, false) => (light, light.brightness(if wall { -5. } else { -7.5 })),
            (Self::Light, true) => {
                let base = light.brightness(if wall { -15. } else { -40. });
                (base, base.brightness(if wall { -5. } else { -7.5 }))
            }
            (Self::Dark, false) => {
                let base = DARK[slot];
                let source = if kind == LayerKind::Segment {
                    light
                } else {
                    base
                };
                (base, source.brightness(if wall { -15. } else { -25. }))
            }
            (Self::Dark, true) => {
                let base = light.brightness(if wall { -20. } else { -50. });
                (base, base.brightness(if wall { -5. } else { -10. }))
            }
        };
        [solid, accent]
    }
}

/// Texture evaluated in absolute layer coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Material {
    /// Solid fill.
    #[default]
    Generic,
    /// Six-pixel tile grid.
    Tile,
    /// Chevron strips.
    Wood,
    /// Horizontal planks.
    WoodHorizontal,
    /// Vertical planks.
    WoodVertical,
    /// Alternating pairs.
    Carpet,
    /// Staggered dots.
    CarpetLow,
    /// High pile pattern.
    CarpetHigh,
    /// Question mark texture.
    #[serde(other)]
    Unknown,
}

impl Material {
    /// Whether this pixel receives the secondary color.
    pub fn accent(self, x: u32, y: u32) -> bool {
        match self {
            Self::Generic => false,
            Self::Tile => x.is_multiple_of(6) || y.is_multiple_of(6),
            Self::Wood => {
                let d = if (x / 8).is_multiple_of(2) {
                    x.wrapping_add(y)
                } else {
                    x.wrapping_sub(y)
                };
                d.is_multiple_of(4)
            }
            Self::WoodHorizontal | Self::WoodVertical => {
                let (main, cross) = if self == Self::WoodHorizontal {
                    (y, x)
                } else {
                    (x, y)
                };
                main.is_multiple_of(5) || cross % 24 == (main / 5 % 2) * 12
            }
            Self::Carpet => (x / 2) % 2 == y % 2,
            Self::CarpetLow => matches!((x % 4, y % 4), (0, 0) | (2, 2)),
            Self::CarpetHigh => {
                // Bit zero is the leftmost column.
                const ROWS: [u8; 8] = [0x41, 0x82, 0x18, 0, 0x44, 0x22, 0, 0x18];
                ROWS[(y % 8) as usize] & (1 << (x % 8)) != 0
            }
            Self::Unknown => {
                const ROWS: [u16; 11] = [0, 0, 0x38, 0x44, 0x40, 0x30, 0x10, 0, 0x10, 0, 0];
                ROWS[(y % 11) as usize] & (1 << (x % 9)) != 0
            }
        }
    }
}
