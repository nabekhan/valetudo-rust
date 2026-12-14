use serde_json::Value;
use std::fs;
use valetudo_protocols::{Error, maps::*};

fn compare(a: &Value, b: &Value, path: &str) {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{path}");
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                compare(x, y, &format!("{path}/{i}"));
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.len(), b.len(), "{path}: {:?} vs {:?}", a.keys(), b.keys());
            for (k, v) in b {
                let actual = a.get(k).unwrap_or_else(|| panic!("missing {path}/{k}"));
                compare(actual, v, &format!("{path}/{k}"));
            }
        }
        (Value::Number(a), Value::Number(b)) => assert_eq!(a.as_f64(), b.as_f64(), "{path}"),
        _ => assert_eq!(a, b, "{path}"),
    }
}
fn fixtures(vendor: &str, count: usize, parse: fn(&[u8]) -> Result<Value, Error>) {
    let mut tested = 0;
    for entry in fs::read_dir(format!("../../backend/test/lib/robots/{vendor}/res/map")).unwrap() {
        let file = entry.unwrap().path();
        if file.extension().is_none_or(|e| e != "bin") {
            continue;
        }
        let data = fs::read(&file).unwrap();
        let name = file.file_stem().unwrap().to_str().unwrap();
        // Neither file is a v2 fixture in DreameMapParser_test.js.
        if matches!(name, "1c_map_01" | "d9_1093_multi_map") {
            continue;
        }
        let expected = if matches!(
            name,
            "viomi_v6_41_no_uniquemapid" | "z10_1156_super_minimal"
        ) {
            Value::Null
        } else {
            serde_json::from_slice(&fs::read(file.with_extension("json")).unwrap()).unwrap()
        };
        let actual = parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        compare(&actual, &expected, name);
        tested += 1;
    }
    assert_eq!(tested, count);
}
#[test]
fn roborock_maps() {
    fixtures("roborock", 8, roborock::parse)
}
#[test]
fn threeirobotix_maps() {
    fixtures("3irobotix", 7, threeirobotix::parse)
}
#[test]
fn dreame_maps() {
    fixtures("dreame", 17, dreame::parse)
}
#[test]
fn midea_maps() {
    let fixture: Value = serde_json::from_str(include_str!("midea.json")).unwrap();
    let mut map = midea::Map::default();
    map.rooms = fixture["rooms"].clone();
    assert_eq!(fixture["updates"].as_array().unwrap().len(), 13);
    for (i, update) in fixture["updates"].as_array().unwrap().iter().enumerate() {
        map.update(update[0].as_str().unwrap(), &update[1]).unwrap();
        compare(
            &map.current(),
            &fixture["snapshots"][i],
            &format!("midea/{i}"),
        );
    }
    map.docked = true;
    compare(&map.current(), &fixture["docked"], "midea/docked");
}
#[test]
fn invalid_or_empty_maps() {
    assert_eq!(roborock::parse(&[0; 64]).unwrap(), Value::Null);
    let mut bad = [0; 28];
    bad[..2].copy_from_slice(b"rr");
    assert_eq!(roborock::parse(&bad).unwrap_err(), Error::Length);
    assert_eq!(dreame::parse(&[0; 20]).unwrap(), Value::Null);
    assert!(threeirobotix::parse(&[0; 60]).is_err());
    let mut map = midea::Map::default();
    assert_eq!(map.to_grid(5, 0), [1, -1]);
    assert!(
        map.update("map", &Value::from("info_map 1 0 0 1 1 invalid"))
            .is_err()
    );
}

#[test]
fn extra_dreame_samples() {
    let snapshots: Vec<Value> = serde_json::from_str(include_str!("dreame.json")).unwrap();
    let first = include_bytes!("../../../backend/test/lib/robots/dreame/res/map/1c_map_01.bin");
    compare(&dreame::parse(first).unwrap(), &snapshots[0], "1c_map_01");
    let multi: Value = serde_json::from_slice(include_bytes!(
        "../../../backend/test/lib/robots/dreame/res/map/d9_1093_multi_map.bin"
    ))
    .unwrap();
    let maps = multi["mapstr"].as_array().unwrap();
    assert_eq!(maps.len() + 1, snapshots.len());
    for (entry, expected) in maps.iter().zip(&snapshots[1..]) {
        let actual = dreame::parse(entry["map"].as_str().unwrap().as_bytes()).unwrap();
        compare(&actual, expected, "d9_1093_multi_map");
    }
}

fn original(mode: &str) -> Vec<Value> {
    let result = std::process::Command::new("node")
        .args(["tests/map_oracle.cjs", mode])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result
        .stdout
        .split(|&b| b == b'\n')
        .filter(|s| !s.is_empty())
        .map(|s| serde_json::from_slice(s).unwrap())
        .collect()
}

#[test]
fn original_binary_uploads() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut counts = [0; 3];
    let mut differences = vec![];
    for case in original("binary").into_iter().chain(original("failures")) {
        let data = STANDARD.decode(case["bytes"].as_str().unwrap()).unwrap();
        let (idx, result) = match case["vendor"].as_str().unwrap() {
            "roborock" => (0, roborock::parse(&data)),
            "dreame" => (1, dreame::parse(&data)),
            "3irobotix" => (2, threeirobotix::parse(&data)),
            _ => unreachable!(),
        };
        counts[idx] += 1;
        if result.is_err() != (case["failed"] == true) {
            differences.push(format!(
                "{} {} expected failure {}, got {:?}",
                case["vendor"],
                case["file"],
                case["failed"],
                result.err()
            ));
            continue;
        }
        if result.is_err() {
            continue;
        }
        compare(
            &result.unwrap(),
            &case["map"],
            case["file"].as_str().unwrap(),
        );
    }
    assert_eq!(counts, [8 + 13, 19 + 13, 7 + 13]);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn original_incremental_updates_and_recovery() {
    let mut map = midea::Map::default();
    let cases = original("incremental");
    assert_eq!(cases.len(), 31);
    let mut differences = vec![];
    for (i, case) in cases.iter().enumerate() {
        let kind = case["kind"].as_str().unwrap();
        map.rooms = case["rooms"].clone();
        let result = map.update(kind, &case["data"]);
        let actual = map.current();
        if result.is_err() != case["failed"] || actual != case["map"] {
            let keys: Vec<_> = case["map"]
                .as_object()
                .unwrap()
                .keys()
                .filter(|k| actual[*k] != case["map"][*k])
                .collect();
            differences.push(format!(
                "{i} {kind}: {result:?}, expected failure {}, differing {keys:?}",
                case["failed"]
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
