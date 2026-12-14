//! Incremental Midea maps. Maintain one Map per robot.
use super::*;

#[derive(Default, Debug)]
pub struct Map {
    pub rooms: Value,
    pub docked: bool,
    size: [i64; 2],
    offset: [i64; 2],
    dock: Option<[i64; 3]>,
    base: Value,
    entities: Vec<Value>,
    active: Vec<String>,
    proper: bool,
}

fn int(v: &Value) -> Result<i64> {
    v.as_i64()
        .filter(|n| i32::try_from(*n).is_ok())
        .ok_or(Error::Map)
}
fn parse(s: &str) -> Result<i64> {
    s.parse::<i32>().map(i64::from).map_err(|_| Error::Map)
}
fn payload(s: &str) -> Result<Vec<u8>> {
    if s.is_empty() {
        return Ok(vec![]);
    }
    if s.len() > LIMIT {
        return Err(Error::Length);
    }
    inflate(s.as_bytes())
}
fn be(b: &[u8], i: usize) -> Result<i64> {
    Ok(i64::from(u16::from_be_bytes(read(b, i)?)))
}

impl Map {
    pub fn reset(&mut self) {
        *self = Self {
            rooms: self.rooms.take(),
            docked: self.docked,
            ..Self::default()
        }
    }
    pub fn coordinates(&self, x: i32, y: i32) -> [i64; 2] {
        self.point(i64::from(x), i64::from(y))
    }
    fn point(&self, x: i64, y: i64) -> [i64; 2] {
        [
            (x - self.offset[0]) * 5,
            (self.size[1] - 1 - y + self.offset[1]) * 5,
        ]
    }
    pub fn to_grid(&self, x: i32, y: i32) -> [i64; 2] {
        [
            round(f64::from(x) / 5.) + self.offset[0],
            self.offset[1] + self.size[1] - 1 - round(f64::from(y) / 5.),
        ]
    }
    pub fn current(&self) -> Value {
        let mut map = if self.base.is_null() {
            Pixels::default().render([0; 2], 5, json!({}), vec![], |_| Value::Null)
        } else {
            self.base.clone()
        };
        let mut entities = self.entities.clone();
        if let Some([x, y, a]) = self.dock {
            let p = self.point(x, y);
            let meta = json!({"angle":(360-a)%360});
            entities.push(entity("charger_location", &p, meta.clone()));
            if self.docked {
                entities.retain(|e| e["type"] != "robot_position");
                entities.push(entity("robot_position", &p, meta));
            }
        }
        map["entities"] = Value::Array(entities);
        map
    }
    /// Apply an individual firmware update. Unrecognized update types leave the map unchanged.
    pub fn update(&mut self, kind: &str, data: &Value) -> Result<()> {
        let s = data.as_str().unwrap_or("");
        match kind {
            "map" => self.image(s)?,
            "track" => self.track(&payload(s)?)?,
            "dockPosition" => {
                let (x, y) = (int(&data["x"])?, int(&data["y"])?);
                self.dock = if x == 0 && y == 0 {
                    None
                } else {
                    Some([x, y, int(&data["angle"])?])
                };
            }
            "evt_active_segments" => {
                self.active = data["segmentIds"]
                    .as_array()
                    .ok_or(Error::Map)?
                    .iter()
                    .map(|id| id.as_str().map_or_else(|| id.to_string(), str::to_owned))
                    .collect()
            }
            "evt_active_zones" => {
                self.clear("active_zone");
                let mut zones = vec![];
                for zone in data["zones"].as_array().ok_or(Error::Map)? {
                    let p = |k: &str| -> Result<_> {
                        Ok(self.point(int(&zone[k]["x"])?, int(&zone[k]["y"])?))
                    };
                    zones.push(rectangle("active_zone", p("pA")?, p("pC")?, json!({})));
                }
                self.entities.extend(zones);
            }
            "virtual" | "forbidden" | "mop_forbidden" => self.restrictions(kind, s)?,
            "semantic_data" => {
                // Semantic packets propagate inflate failures but discard invalid protobufs.
                self.clear("obstacle");
                let bytes = payload(s)?;
                if let Ok(obstacles) = semantic::obstacles(self, &bytes) {
                    self.entities.extend(obstacles);
                }
            }
            "user_defined_carpet" => {
                // The original catches both decompression and record errors here.
                self.clear("carpet");
                if let Ok(rugs) = payload(s).and_then(|bytes| self.carpets(&bytes)) {
                    self.entities.extend(rugs);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn clear(&mut self, kind: &str) {
        self.entities.retain(|e| e["type"] != kind);
    }
    fn image(&mut self, s: &str) -> Result<()> {
        let fields: Vec<_> = s.splitn(7, ' ').collect();
        let ["info_map", id, l, b, r, t, encoded] = fields.as_slice() else {
            return Ok(());
        };
        if [id, l, b, r, t]
            .iter()
            .any(|v| v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()))
            || encoded.is_empty()
            || !encoded
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            return Ok(());
        }
        let (left, bottom) = (parse(l)?, parse(b)?);
        let (w, h) = (parse(r)? - left + 1, parse(t)? - bottom + 1);
        let bytes = payload(encoded)?;
        let proper = bytes.first() == Some(&170);
        if self.proper && !proper {
            return Ok(());
        }
        // Firmware sometimes pads a row or omits trailing void pixels. Bound
        // work to the advertised rectangle and the data actually received.
        let area = w
            .checked_mul(h)
            .filter(|&n| w > 0 && h > 0 && n <= LIMIT as i64)
            .ok_or(Error::Length)?;
        let mut pixels = Pixels::default();
        for (i, &v) in bytes.iter().take(area as usize).enumerate() {
            let kind = match (proper, v) {
                (true, 1..=98) => Layer::Segment(v),
                (true, 99 | 251 | 255) | (false, 2 | 255) => Layer::Wall,
                (true, 100..=109) | (false, 1) => Layer::Floor,
                _ => continue,
            };
            pixels.add(kind, i as i64 % w, h - 1 - i as i64 / w);
        }
        self.size = [w, h];
        self.offset = [left, bottom];
        self.proper = proper;
        self.base = pixels.render([w * 5, h * 5], 5, json!({}), vec![], |id| {
            let id = id.to_string();
            let room = &self.rooms[&id];
            let material = match &room["material"] {
                v if v == 2 || v == "2" => "wood",
                v if v == 3 || v == "3" => "tile",
                _ => "generic",
            };
            let mut meta =
                json!({"segmentId":id,"active":self.active.contains(&id),"material":material});
            if let Some(name) = room["name"]
                .as_str()
                .filter(|s| !s.is_empty() && *s != "未命名")
            {
                meta["name"] = json!(name)
            }
            meta
        });
        Ok(())
    }
    fn track(&mut self, data: &[u8]) -> Result<()> {
        self.entities.retain(|e| {
            !matches!(
                e["type"].as_str(),
                Some("path" | "robot_position" | "predicted_path")
            )
        });
        let (records, rem) = data.as_chunks::<6>();
        if !rem.is_empty() {
            return Err(Error::Length);
        }
        let mut entities = vec![];
        let mut robot = None;
        for group in records.chunk_by(|a, b| a[4..] == b[4..]) {
            let kind = be(&group[0], 4)?;
            if kind == 2400 {
                continue;
            }
            let mut p = vec![];
            for record in group {
                p.extend(self.point(be(record, 0)?, be(record, 2)?))
            }
            let angle = heading(&p).map_or(0, |a| (a + 90) % 360);
            robot = Some(entity(
                "robot_position",
                &p[p.len() - 2..],
                json!({"angle":angle}),
            ));
            if !matches!(kind, 10 | 20 | 40 | 120 | 160 | 170 | 180 | 190) {
                entities.push(entity("path", &p, json!({"vendorPathType":kind})))
            }
        }
        self.entities.extend(entities);
        self.entities.extend(robot);
        Ok(())
    }
    fn restrictions(&mut self, kind: &str, s: &str) -> Result<()> {
        let (prefix, kind) = match kind {
            "virtual" => ("line", "virtual_wall"),
            "forbidden" => ("forbid_zone", "no_go_area"),
            _ => ("forbid_zone", "no_mop_area"),
        };
        self.clear(kind);
        if s.starts_with(prefix) {
            // The last field is a firmware flag (sometimes empty), not a point.
            let mut fields = s.split(' ');
            fields.next();
            fields.next_back();
            let points = fields.map(parse).collect::<Result<Vec<_>>>()?;
            let (groups, rem) = points.as_chunks::<4>();
            if !rem.is_empty() {
                return Ok(());
            }
            for &[x, y, u, v] in groups {
                let (a, b) = (self.point(x, y), self.point(u, v));
                self.entities.push(if kind == "virtual_wall" {
                    entity(kind, &[a, b].concat(), json!({}))
                } else {
                    rectangle(kind, a, b, json!({}))
                });
            }
        }
        Ok(())
    }
    fn carpets(&self, data: &[u8]) -> Result<Vec<Value>> {
        let mut rugs = BTreeMap::new();
        if let [2, n, rest @ ..] = data {
            for i in 0..usize::from(*n) {
                let b = rest.get(i * 14..i * 14 + 14).ok_or(Error::Length)?;
                let a = self.point(be(b, 6)?, be(b, 8)? + 1);
                let c = self.point(be(b, 10)? + 1, be(b, 12)?);
                rugs.insert(b[0], rectangle("carpet", a, c, json!({"id":b[0]})));
            }
        }
        Ok(rugs.into_values().collect())
    }
}
fn rectangle(kind: &str, [x, y]: [i64; 2], [u, v]: [i64; 2], meta: Value) -> Value {
    let (l, r, t, b) = (x.min(u), x.max(u), y.min(v), y.max(v));
    entity(kind, &[l, t, r, t, r, b, l, b], meta)
}
mod semantic;
