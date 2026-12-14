//! 3irobotix map input and the inverse transform used by Viomi editing commands.
use super::{Error, Result, array, numeric};
use serde_json::{Value, json};
use valetudo_protocols::maps::threeirobotix as decoder;

/// Decode a zlib upload into Valetudo geometry before publication.
pub fn parse(bytes: &[u8]) -> Result<Value> {
    validate(decoder::parse(bytes)?)
}

/// Decode an inflated image. The vendor parser ignores short headers.
pub fn parse_raw(bytes: &[u8]) -> Result<Value> {
    validate(decoder::parse_raw(bytes)?)
}

fn validate(map: Value) -> Result<Value> {
    // The protocol decoder uses integer centers. With an odd width in cm,
    // JS would produce half-integer points, which MapEntity rejects.
    if map["size"]["x"].as_u64().is_some_and(|w| w % 2 == 1)
        && map["entities"].as_array().is_some_and(|a| !a.is_empty())
    {
        return Err(Error::Invalid("Only integer coordinates are allowed"));
    }
    Ok(map)
}

#[derive(Debug, Clone, Copy)]
pub struct Geometry {
    center: f64,
    height: f64,
}
impl Geometry {
    /// Map dimensions in Valetudo centimeters. Both axes use the horizontal center.
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            center: width / 2. / 100.,
            height,
        }
    }
    pub fn to_vendor(self, x: f64, y: f64) -> [f64; 2] {
        [
            x / 100. - self.center,
            (self.height - y) / 100. - self.center,
        ]
    }
    fn point(self, p: &Value) -> Result<[f64; 2]> {
        let coord = |k: &str| numeric(&p[k]).ok_or(Error::Invalid("Invalid point"));
        Ok(self.to_vendor(coord("x")?, coord("y")?))
    }
    pub(super) fn split_point(self, p: &Value) -> Result<String> {
        let [x, y] = self.point(p)?.map(|n| {
            let scaled = (n + f64::EPSILON) * 100.;
            let lower = scaled.floor();
            let rounded = if scaled - lower >= 0.5 {
                lower + 1.
            } else {
                lower
            };
            (rounded + 0.) / 100.
        });
        Ok(format!("{x}_{y}"))
    }
    pub(super) fn zones(self, zones: &Value) -> Result<Value> {
        let zones = array(zones)?;
        let mut params = vec![json!(zones.len())];
        for (i, zone) in zones.iter().enumerate() {
            let [x1, y1] = self.point(&zone["points"]["pA"])?;
            let [x2, y2] = self.point(&zone["points"]["pC"])?;
            params.push(encoded(i, 0, &[x1, y1, x1, y2, x2, y2, x2, y1]));
        }
        Ok(Value::Array(params))
    }
    pub(super) fn restrictions(self, input: &Value) -> Result<Value> {
        let walls = array(&input["virtualWalls"])?;
        let zones = array(&input["restrictedZones"])?;
        let mut params = vec![json!(walls.len() + zones.len())];
        for (shapes, kind, count) in [(walls, 2, 2), (zones, 3, 4)] {
            for shape in shapes {
                let mut coords = Vec::with_capacity(count * 2);
                for key in &["pA", "pB", "pC", "pD"][..count] {
                    coords.extend(self.point(&shape["points"][*key])?);
                }
                params.push(encoded(params.len(), kind, &coords));
            }
        }
        Ok(Value::Array(params))
    }
}

fn encoded(index: usize, kind: u8, coords: &[f64]) -> Value {
    use std::fmt::Write;
    let mut s = format!("{index}_{kind}");
    for &v in coords {
        // JS toFixed rounds exact decimal ties away from zero. At four
        // places a binary float is exactly halfway at an odd multiple of 1/32.
        let n = if (v * 16.).fract().abs() == 0.5 {
            (v * 10000.).round() / 10000.
        } else {
            v + 0.
        };
        write!(s, "_{n:.4}").expect("writing to String");
    }
    Value::String(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_centimeter_entities_are_invalid() {
        for width in [3u32, 4] {
            let path = 88 + width as usize * 2;
            let mut data = vec![0; path + 21];
            data[0] = 7;
            data[60..64].copy_from_slice(&width.to_le_bytes());
            data[64..68].copy_from_slice(&2u32.to_le_bytes());
            data[84..88].copy_from_slice(&0.05f32.to_le_bytes());
            data[88..path].fill(1);
            data[path + 8] = 1;
            let parsed = parse_raw(&data);
            if width == 3 {
                assert_eq!(
                    parsed.unwrap_err().to_string(),
                    "Only integer coordinates are allowed"
                );
            } else {
                let map = parsed.unwrap();
                assert_eq!(map["entities"][0]["points"], json!([10, 0]));
                assert_eq!(map["entities"][1]["type"], "robot_position");
            }
        }
        assert_eq!(parse_raw(&[0, 0]).unwrap(), Value::Null);
    }

    #[test]
    fn rectangular_map_and_decimal_ties() {
        assert_eq!(
            Geometry::new(4000., 3000.).to_vendor(500., 600.),
            [-15., 4.]
        );
        assert_eq!(
            encoded(1, 2, &[0.03125, -0.03125, -0., -0.00001]),
            "1_2_0.0313_-0.0313_0.0000_-0.0000"
        );
    }
}
