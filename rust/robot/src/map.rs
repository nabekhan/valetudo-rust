use serde_json::{Value, json};
use std::time::{Duration, Instant};
use uuid::Uuid;

const MIN: u32 = 200;
const MAX: u32 = 800;
const PIXEL: u32 = 5;
const WIDTH: u32 = MAX - MIN + 1;
const FLOOR: u32 = WIDTH * WIDTH;
const WALL: u32 = WIDTH * 4;

// MockValetudoRobot enumerates y first. It never sorts into runs, so each pixel
// has a count of 1, including both copies of each corner on the wall.
fn layer(kind: &str, count: u32, pixels: impl Iterator<Item = (u32, u32)>) -> Value {
    let mut data = Vec::with_capacity(3 * count as usize);
    for (x, y) in pixels {
        data.extend([x.into(), y.into(), Value::from(1)]);
    }
    let mid = MIN.midpoint(MAX);
    let bounds = json!({"min":MIN,"max":MAX,"mid":mid,"avg":mid});
    let mut layer = json!({"__class":"MapLayer","metaData":{"area":count*PIXEL*PIXEL},
      "type":kind,"pixels":[],"dimensions":{"x":bounds,"y":bounds,"pixelCount":count}});
    layer["compressedPixels"] = Value::Array(data);
    layer
}

#[derive(Debug)]
struct Movement {
    due: Instant,
    target: [f64; 2],
    angle: Option<i32>,
    origin: [f64; 2],
}

#[derive(Debug)]
pub(super) struct Map {
    nonce: Uuid,
    position: [f64; 2],
    angle: i32,
    path: Vec<[f64; 2]>,
    pending: Vec<Movement>,
    pub revision: u64,
    path_created_at: Option<u64>,
}

impl Default for Map {
    fn default() -> Self {
        Self {
            nonce: Uuid::new_v4(),
            position: [1050., 1050.],
            angle: 180,
            path: Vec::new(),
            pending: Vec::new(),
            revision: 0,
            path_created_at: None,
        }
    }
}

fn coordinate(value: f64) -> Value {
    if value.fract() == 0. && value.abs() < (i64::MAX as f64) {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

fn path_entity(kind: &str, points: impl Iterator<Item = f64>) -> Value {
    json!({"__class":"PathMapEntity","type":kind,"metaData":{},"points":points.map(coordinate).collect::<Vec<_>>()})
}

impl Map {
    // The simulator's floor and walls are deterministic. Save only the dynamic
    // data so an RSS-triggered restart never materializes a million JSON numbers.
    pub fn checkpoint(&self) -> Value {
        json!({"nonce":self.nonce.to_string(),"position":self.position,"angle":self.angle,"path":self.path})
    }

    pub fn recover(data: Value) -> Option<Self> {
        #[derive(serde::Deserialize)]
        struct Snapshot {
            nonce: String,
            position: [f64; 2],
            angle: i32,
            path: Vec<[f64; 2]>,
        }
        let saved = serde_json::from_value::<Snapshot>(data).ok()?;
        if !(-1_000_000..=1_000_000).contains(&saved.angle) {
            return None;
        }
        Some(Self {
            nonce: Uuid::parse_str(&saved.nonce).ok()?,
            position: saved.position,
            angle: saved.angle,
            path: saved.path,
            ..Self::default()
        })
    }

    pub fn reset(&mut self) {
        *self = Self {
            revision: self.revision + 1,
            ..Self::default()
        };
    }

    pub fn goto(&mut self, now: Instant, target: [f64; 2]) {
        self.pending.push(Movement {
            due: now + Duration::from_secs(2),
            target,
            angle: None,
            origin: self.position,
        });
        self.revision += 1;
        if self.path.is_empty() {
            self.path.push(self.position);
            self.path_created_at = Some(self.revision);
        }
    }

    pub fn manual(&mut self, now: Instant, command: &str) -> Result<(), &'static str> {
        let mut angle = self.angle;
        let mut target = self.position;
        match command {
            "rotate_clockwise" => angle += 30,
            "rotate_counterclockwise" => angle -= 30,
            "forward" | "backward" => {
                let radians = (f64::from(angle) - 90.).to_radians();
                let distance = f64::from(PIXEL) * if command == "forward" { 30. } else { -30. };
                target[0] += radians.cos() * distance;
                target[1] += radians.sin() * distance;
            }
            _ => return Err("Invalid movementCommand."),
        }
        self.pending.push(Movement {
            due: now + Duration::from_millis(250),
            target,
            angle: Some(angle),
            origin: self.position,
        });
        self.pending.sort_by_key(|movement| movement.due);
        Ok(())
    }

    pub fn advance(&mut self, now: Instant) {
        let completed = self.pending.partition_point(|movement| movement.due <= now);
        for movement in self.pending.drain(..completed) {
            self.position = movement.target;
            if let Some(angle) = movement.angle {
                self.angle = angle;
            } else {
                self.path.push(self.position);
            }
            self.revision += 1;
        }
    }

    fn entities(&self, event: bool) -> Vec<Value> {
        let mut entities = vec![
            json!({"__class":"PointMapEntity","metaData":{},"points":[1050,1000],"type":"charger_location"}),
            json!({"__class":"PointMapEntity","metaData":{"angle":self.angle},"points":self.position.map(coordinate),"type":"robot_position"}),
        ];
        // MockGoToLocation emits the prediction before adding the initial
        // path. A subsequent GET already sees that path.
        let mut path_added = event && self.path_created_at == Some(self.revision);
        for movement in self.pending.iter().filter(|m| m.angle.is_none()) {
            entities.push(path_entity(
                "predicted_path",
                movement.origin.into_iter().chain(movement.target),
            ));
            if !path_added && self.path.len() == 1 {
                entities.push(path_entity("path", self.path.iter().flatten().copied()));
                path_added = true;
            }
        }
        if !path_added && !self.path.is_empty() {
            entities.insert(2, path_entity("path", self.path.iter().flatten().copied()));
        }
        entities
    }

    pub fn snapshot(&self, event: bool) -> Value {
        let mut map = json!({"__class":"ValetudoMap","metaData":{"nonce":self.nonce.to_string(),"version":2,"pendingMapChange":true,"totalLayerArea":(FLOOR+WALL)*PIXEL*PIXEL},
            "pixelSize":PIXEL,"size":{"x":5000,"y":5000},"entities":self.entities(event)});
        let floor = (MIN..=MAX).flat_map(|x| (MIN..=MAX).map(move |y| (x, y)));
        let wall = (MIN..=MAX)
            .flat_map(|x| [(x, MIN), (x, MAX)])
            .chain((MIN..=MAX).flat_map(|y| [(MIN, y), (MAX, y)]));
        map["layers"] = Value::Array(vec![
            layer("floor", FLOOR, floor),
            layer("wall", WALL, wall),
        ]);
        map
    }
}

#[test]
fn motion_and_reset() {
    let mut map = Map::default();
    let now = Instant::now();
    map.manual(now, "forward").unwrap();
    map.advance(now + Duration::from_millis(249));
    assert_eq!(map.position, [1050., 1050.]);
    map.advance(now + Duration::from_millis(250));
    assert_eq!(map.position, [1050., 1200.]);
    map.goto(now, [2010., 3050.]);
    assert_eq!(map.entities(false)[2]["type"], "predicted_path");
    assert_eq!(map.entities(true).len(), 3);
    assert_eq!(map.entities(false)[3]["type"], "path");
    map.advance(now + Duration::from_secs(2));
    assert_eq!(
        map.entities(false)[2]["points"],
        json!([1050, 1200, 2010, 3050])
    );
    let nonce = map.nonce;
    map.reset();
    assert_ne!(nonce, map.nonce);
    assert_eq!(map.entities(false).len(), 2);
}

#[test]
fn checkpoint_restores_motion_without_reissuing_commands() {
    let mut map = Map::default();
    let now = Instant::now();
    map.goto(now, [2000., 1500.]);
    map.advance(now + Duration::from_secs(3));
    let saved = map.checkpoint();
    let mut next = Map::recover(saved.clone()).unwrap();
    next.advance(now + Duration::from_secs(5));
    assert_eq!(next.checkpoint(), saved);
    assert_eq!(next.entities(false), map.entities(false));
    assert!(Map::recover(json!({"nonce":"bad"})).is_none());
}
