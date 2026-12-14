//! Decode vendor maps into the Valetudo v2 JSON shape, omitting the random nonce.
use crate::Error;
#[cfg(any(feature = "dreame", feature = "midea"))]
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
#[cfg(any(feature = "dreame", feature = "midea"))]
use flate2::read::ZlibDecoder;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Read};

#[cfg(feature = "dreame")]
pub mod dreame;
#[cfg(feature = "midea")]
pub mod midea;
#[cfg(feature = "roborock")]
pub mod roborock;
#[cfg(feature = "viomi")]
pub mod threeirobotix;

type Result<T> = std::result::Result<T, Error>;
const LIMIT: usize = 16 * 1024 * 1024;
fn decompress(reader: impl Read) -> Result<Vec<u8>> {
    let mut data = vec![];
    reader
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| Error::Compression)?;
    if data.len() > LIMIT {
        return Err(Error::Length);
    }
    Ok(data)
}
fn read<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N]> {
    bytes
        .get(offset..)
        .and_then(|s| s.first_chunk())
        .copied()
        .ok_or(Error::Length)
}
#[cfg(any(feature = "roborock", feature = "viomi"))]
fn word(bytes: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(read(bytes, offset)?))
}
#[cfg(any(feature = "roborock", feature = "viomi"))]
fn dword(bytes: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(read(bytes, offset)?))
}
fn round(v: f64) -> i64 {
    (v + 0.5).floor() as i64
}
#[cfg(any(feature = "roborock", feature = "viomi", feature = "midea"))]
fn heading(points: &[i64]) -> Option<i64> {
    let [.., x0, y0, x1, y1] = points else {
        return None;
    };
    Some(round(
        ((y1 - y0) as f64).atan2((x1 - x0) as f64).to_degrees(),
    ))
}
fn entity(kind: &str, points: &[i64], meta: Value) -> Value {
    let class = match kind {
        "path" | "predicted_path" => "PathMapEntity",
        "robot_position" | "charger_location" | "go_to_target" | "obstacle" => "PointMapEntity",
        "virtual_wall" | "curtain" | "threshold" => "LineMapEntity",
        _ => "PolygonMapEntity",
    };
    json!({"__class":class,"type":kind,"points":points,"metaData":meta})
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Layer {
    Floor,
    Wall,
    Segment(u8),
}
#[derive(Default)]
struct Pixels(BTreeMap<Layer, Vec<[i64; 2]>>);
impl Pixels {
    fn add(&mut self, layer: Layer, x: i64, y: i64) {
        self.0.entry(layer).or_default().push([x, y]);
    }
    fn render(
        self,
        size: [i64; 2],
        pixel: i64,
        mut meta: Value,
        entities: Vec<Value>,
        segment: impl Fn(u8) -> Value,
    ) -> Value {
        let mut total = 0;
        let mut layers = vec![];
        for (layer, mut pixels) in self.0 {
            let (kind, mut info) = match layer {
                Layer::Floor => ("floor", json!({})),
                Layer::Wall => ("wall", json!({})),
                Layer::Segment(id) => ("segment", segment(id)),
            };
            let area = pixels.len() as i64 * pixel * pixel;
            info["area"] = json!(area);
            total += area;
            pixels.sort_unstable_by_key(|&[x, y]| (y, x));
            let dimensions = |axis: usize| {
                let mut min = i64::MAX;
                let mut max = i64::MIN;
                let mut sum = 0;
                for p in &pixels {
                    min = min.min(p[axis]);
                    max = max.max(p[axis]);
                    sum += p[axis];
                }
                json!({"min":min,"max":max,"mid":(min+max+1).div_euclid(2),"avg":round(sum as f64/pixels.len() as f64)})
            };
            let mut runs: Vec<i64> = vec![];
            for &[x, y] in &pixels {
                match runs.as_mut_slice() {
                    [.., start, row, count] if *row == y && x <= *start + *count => {
                        if x != *start {
                            *count += 1
                        }
                    }
                    _ => runs.extend([x, y, 1]),
                }
            }
            layers.push(json!({
                "__class":"MapLayer", "metaData":info, "type":kind, "pixels":[],
                "dimensions":{"x":dimensions(0),"y":dimensions(1),"pixelCount":pixels.len()},
                "compressedPixels":runs
            }));
        }
        meta["version"] = json!(2);
        meta["totalLayerArea"] = json!(total);
        let mut map = json!({
            "__class":"ValetudoMap", "size":{"x":size[0],"y":size[1]},
            "pixelSize":pixel, "metaData":meta
        });
        map["layers"] = Value::Array(layers);
        map["entities"] = Value::Array(entities);
        map
    }
}
#[cfg(any(feature = "dreame", feature = "midea"))]
fn base64(bytes: &[u8]) -> Result<Vec<u8>> {
    let normalized: Vec<_> = bytes
        .iter()
        .filter_map(|&b| match b {
            b'-' => Some(b'+'),
            b'_' => Some(b'/'),
            b'=' => None,
            _ if b.is_ascii_whitespace() => None,
            _ => Some(b),
        })
        .collect();
    STANDARD_NO_PAD
        .decode(normalized)
        .map_err(|_| Error::Compression)
}
#[cfg(any(feature = "dreame", feature = "midea"))]
fn inflate(bytes: &[u8]) -> Result<Vec<u8>> {
    decompress(ZlibDecoder::new(base64(bytes)?.as_slice()))
}
