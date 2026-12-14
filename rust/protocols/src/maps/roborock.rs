//! Roborock RR map blocks.
use super::*;
use flate2::read::GzDecoder;

#[derive(Clone, Copy, Default)]
struct Block<'a> {
    header: &'a [u8],
    data: &'a [u8],
}
impl Block<'_> {
    fn count(self) -> Result<usize> {
        if self.header.is_empty() {
            Ok(0)
        } else {
            Ok(dword(self.header, 8)? as usize)
        }
    }
    fn image(self) -> Result<Option<Pixels>> {
        let segmented = match self.header.len() {
            0 => return Ok(None),
            24 => false,
            28 => true,
            _ => return Err(Error::Map),
        };
        let offset = self.header.len() - 16;
        let field = |i| read(self.header, i).map(i32::from_le_bytes).map(i64::from);
        let top = field(offset)?;
        let left = field(offset + 4)?;
        let height = field(offset + 8)?;
        let width = field(offset + 12)?;
        if width <= 0 || height <= 0 {
            return Ok(None);
        }
        let mut pixels = Pixels::default();
        for (i, &p) in self.data.iter().enumerate() {
            let kind = match p & 7 {
                0 => continue,
                1 => Layer::Wall,
                _ if segmented && p >> 3 != 0 => Layer::Segment(p >> 3),
                _ => Layer::Floor,
            };
            pixels.add(kind, i as i64 % width + left, 1023 - top - i as i64 / width);
        }
        Ok(Some(pixels))
    }
}
fn coords(data: &[u8]) -> Result<Vec<i64>> {
    if !data.len().is_multiple_of(4) {
        return Err(Error::Length);
    }
    Ok(data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let x = i64::from(u16::from_le_bytes([p[0], p[1]]));
            let y = i64::from(u16::from_le_bytes([p[2], p[3]]));
            [(x + 5) / 10, (51205 - y).div_euclid(10)]
        })
        .collect())
}
fn obstacle(id: u16) -> String {
    match id {
        0 | 48 => "Cable",
        1 => "Feces",
        2 => "Shoe",
        3 | 4 => "Pedestal",
        5 => "Power Strip",
        9 => "Bathroom Scale",
        10 | 34 | 51 => "Fabric",
        18 | 42 => "Obstacle",
        25 => "Dustpan",
        26 | 27 => "Furniture",
        49 => "Cat",
        50 => "Dog",
        _ => return format!("Unknown ID {id}"),
    }
    .into()
}
/// Accept raw RR or gzip bytes. Missing image data yields JSON null.
pub fn parse(bytes: &[u8]) -> Result<Value> {
    let raw;
    let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
        raw = decompress(GzDecoder::new(bytes))?;
        &raw
    } else {
        bytes
    };
    if !bytes.starts_with(b"rr") {
        return Ok(Value::Null);
    }
    if bytes.len() > LIMIT {
        return Err(Error::Length);
    }
    // PARSE_METADATA ends with the 16-bit sequence at byte 16.
    // JS subarray(20) yields no blocks for an 18 or 19 byte header.
    if bytes.len() < 18 {
        return Err(Error::Length);
    }
    let mut rest = bytes.get(20..).unwrap_or_default();
    let mut blocks = [Block::default(); 33];
    while !rest.is_empty() {
        let kind = usize::from(word(rest, 0)?);
        let h = usize::from(word(rest, 2)?);
        let n = dword(rest, 4)? as usize;
        if h < 8 || h > rest.len() || n > rest.len() - h {
            return Err(Error::Length);
        }
        if let Some(b) = blocks.get_mut(kind) {
            *b = Block {
                header: &rest[..h],
                data: &rest[h..h + n],
            };
        }
        rest = &rest[h + n..];
    }
    let Some(pixels) = blocks[2].image()? else {
        return Ok(Value::Null);
    };
    let mut entities = vec![];
    let path = coords(blocks[3].data)?;
    let mut angle = heading(&path).unwrap_or(0);
    if !path.is_empty() {
        entities.push(entity("path", &path, json!({})))
    }
    if !blocks[5].data.is_empty() {
        entities.push(entity(
            "predicted_path",
            &coords(blocks[5].data)?,
            json!({}),
        ))
    }
    for (key, kind) in [
        (1, "charger_location"),
        (8, "robot_position"),
        (7, "go_to_target"),
    ] {
        let data = blocks[key].data;
        if data.is_empty() {
            continue;
        }
        let x = read::<2>(data, 0)?;
        let y = read::<2>(data, if key == 7 { 2 } else { 4 })?;
        let mut meta = json!({});
        if key == 8 {
            if data.len() >= 12 {
                angle = -i64::from(i32::from_le_bytes(read(data, 8)?));
            }
            meta["angle"] = json!((angle + 450) % 360);
        }
        entities.push(entity(kind, &coords(&[x, y].concat())?, meta));
    }
    for (key, kind, size) in [
        (6, "active_zone", 8),
        (9, "no_go_area", 16),
        (12, "no_mop_area", 16),
        (10, "virtual_wall", 8),
    ] {
        if blocks[key].count()? == 0 {
            continue;
        }
        for chunk in blocks[key].data.chunks(size) {
            if chunk.len() != size {
                return Err(Error::Length);
            }
            let mut p = coords(chunk)?;
            if key == 6 {
                p = vec![p[0], p[1], p[0], p[3], p[2], p[3], p[2], p[1]];
            }
            entities.push(entity(kind, &p, json!({})));
        }
    }
    let obstacles = blocks[15];
    let n = obstacles.count()?;
    if let Some(size) = obstacles.data.len().checked_div(n) {
        if size < 8 {
            return Err(Error::Length);
        }
        for p in obstacles.data.chunks(size) {
            let label = format!(
                "{} ({}%)",
                obstacle(word(p, 4)?),
                (u32::from(word(p, 6)?) + 50) / 100
            );
            entities.push(entity(
                "obstacle",
                &coords(&p[..4])?,
                json!({"label":label}),
            ));
        }
    }
    let active = if blocks[11].count()? > 0 {
        blocks[11].data
    } else {
        &[]
    };
    Ok(pixels.render(
        [5120; 2],
        5,
        json!({"vendorMapId":word(bytes,12)?}),
        entities,
        |id| {
            let mut meta = json!({"segmentId":id.to_string(),"active":active.contains(&id)});
            let dir = blocks[32]
                .data
                .as_chunks::<3>()
                .0
                .iter()
                .rev()
                .find(|p| p[0] == id)
                .map(|p| u16::from_le_bytes([p[1], p[2]]));
            let material = match blocks[24].data.get(usize::from(id)) {
                Some(0) => "generic",
                Some(3) => match dir {
                    Some(0) => "wood_horizontal",
                    Some(90) => "wood_vertical",
                    _ => "wood",
                },
                Some(4) => "tile",
                _ => return meta,
            };
            meta["material"] = json!(material);
            meta
        },
    ))
}
