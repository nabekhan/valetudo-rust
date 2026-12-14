//! Offline command boundary for rust/checks/models.py. No transport is bound.
use crate::{dreame::Dreame, midea::Midea, miio, msmart, roborock::Roborock, viomi::Viomi, wifi};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use tokio::runtime::Runtime;
use valetudo_robot::{
    Robot, ValetudoRobot,
    registry::{self, Family},
};

type HostLog = std::sync::Arc<std::sync::Mutex<Vec<Value>>>;
struct Rooms {
    document: std::sync::Mutex<Option<Value>>,
    writes: HostLog,
}
impl crate::midea::RoomStore for Rooms {
    fn load(&self) -> std::io::Result<Option<Value>> {
        Ok(self.document.lock().unwrap().clone())
    }
    fn replace(&self, data: &Value) -> std::io::Result<()> {
        self.writes.lock().unwrap().push(data.clone());
        *self.document.lock().unwrap() = Some(data.clone());
        Ok(())
    }
}

fn request(runtime: &Runtime, case: &Value, replies: Vec<Value>) -> Value {
    let model = case["model"].as_str().unwrap();
    let profile = registry::profiles()
        .iter()
        .find(|p| p.implementation == model)
        .unwrap();
    let embedded = case["mode"] == "embedded";
    let method = case["method"].as_str().unwrap();
    let cap = case["name"].as_str().unwrap();
    let resource = case["resource"].as_str().unwrap();
    let body = &case["body"];
    let loaded = case["variant"] == "loadedMap";
    let load = |name: &str| {
        fs::read(PathBuf::from(std::env::var_os("VALETUDO_MODEL_REPLAY").unwrap()).join(name))
            .unwrap()
    };
    let host = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut calls = Vec::new();
    macro_rules! run {
        ($driver:expr, $trace:expr) => {{
            let mut driver = $driver;
            let link = host.clone();
            let scan = host.clone();
            driver.wifi = Some(wifi::Wifi::new(
                move || {
                    link.lock().unwrap().push(json!("link"));
                    wifi::Link { stdout:"Not connected.\n".into(), addresses:vec![] }
                },
                move || {
                    scan.lock().unwrap().push(json!("scan"));
                    async { Ok(String::new()) }
                },
            ));
            let before = json!(driver.attributes());
            let revision = driver.map_revision();
            let result = crate::live::dispatch_capability(
                driver.profile(), embedded, method, cap, resource, body, |op, args| {
                    calls.push(op.to_owned());
                    runtime.block_on(driver.execute(cap, op, &args)).map_err(|err| err.to_string())
                },
            );
            let after = json!(driver.attributes());
            let updates = driver.map_revision() - revision;
            drop(driver);
            let wire = runtime.block_on($trace).unwrap();
            json!({ "before":before,"result":result,"after":after,"wire":wire, "host":*host.lock().unwrap(),"calls":calls,"mapUpdates":updates })
        }}
    }
    let _guard = runtime.enter();
    match profile.family() {
        Family::Mock => {
            let mut robot = Robot::with_random_source(|| 0.5);
            robot.0.set_embedded(embedded);
            let before = robot.0.attributes();
            let revision = robot.0.map_revision();
            let result = robot.request(
                method,
                &format!("/api/v2/robot/capabilities/{cap}/{resource}"),
                body,
            );
            json!({"before":before,"result":result,"after":robot.0.attributes(),"wire":[],"host":[],"mapUpdates":robot.0.map_revision() - revision})
        }
        Family::Midea => {
            let (client, trace) = msmart::Client::replay(replies);
            let driver = Midea::from_profile(client, profile, embedded).map(|mut d| {
                let speaker = host.clone();
                d.set_speaker(move || {
                    speaker.lock().unwrap().push(json!("speaker"));
                    Ok(())
                });
                d.set_room_store(Rooms {
                    document: std::sync::Mutex::new((case["variant"] == "storedRooms").then(
                        || json!({"rooms":[{"id":3,"name":"Study","groundMaterialType":2}]}),
                    )),
                    writes: host.clone(),
                });
                if loaded {
                    let data: Value = serde_json::from_slice(&load("midea.json")).unwrap();
                    for update in data["updates"].as_array().unwrap() {
                        d.upload(update[0].as_str().unwrap(), &update[1]).unwrap();
                    }
                }
                d
            });
            run!(driver.unwrap(), trace)
        }
        vendor => {
            let (client, trace) =
                miio::Client::replay(miio::Model::from_profile(profile).unwrap(), replies);
            match vendor {
                Family::Roborock => {
                    let mut d = Roborock::new(client, embedded).unwrap();
                    if loaded {
                        d.apply(&json!({"map_status":23,"lab_status":3})).unwrap();
                        assert!(
                            runtime
                                .block_on(d.parse_map(&load("roborock.bin")))
                                .unwrap()
                        );
                    }
                    run!(d, trace)
                }
                Family::Dreame => {
                    let mut d = Dreame::new(client, embedded).unwrap();
                    if loaded {
                        assert!(d.upload(&load("dreame.bin")).unwrap());
                    }
                    run!(d, trace)
                }
                Family::Viomi => {
                    let mut d = Viomi::new(client, embedded).unwrap();
                    if loaded {
                        assert!(d.upload(&load("viomi.bin")).unwrap());
                    }
                    run!(d, trace)
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn model_replay() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let Some(dir) = std::env::var_os("VALETUDO_MODEL_REPLAY").map(PathBuf::from) else {
        for profile in registry::profiles() {
            for mode in ["embedded", "standalone"] {
                let case = json!({"model":profile.implementation,"mode":mode,"method":"PUT","name":"BasicControlCapability","resource":"","body":{"action":"invalid"}});
                let row = request(&runtime, &case, vec![]);
                assert_eq!(row["result"], json!([400, null]), "{case}");
                assert_eq!(row["before"], row["after"]);
                assert_eq!(row["wire"], json!([]));
            }
        }
        return;
    };
    let read = |file: &str| {
        serde_json::from_slice::<Vec<Value>>(&fs::read(dir.join(file)).unwrap()).unwrap()
    };
    let cases = read("requests.json");
    let reference = read("reference.json");
    assert_eq!(cases.len(), reference.len());
    let rows: Vec<_> = cases
        .iter()
        .zip(reference)
        .map(|(case, row)| {
            let replies = row["wire"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| pair[1].clone())
                .collect();
            request(&runtime, case, replies)
        })
        .collect();
    fs::write(dir.join("rust.json"), serde_json::to_vec(&rows).unwrap()).unwrap();
}
