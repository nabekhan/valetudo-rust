//! Keep vendor profiles out of the target binary unless selected. Capability
//! descriptors are shared across models, so remap both lists through one table.
use serde_json::Value;
use std::{env, fs, path::PathBuf};

fn enabled(model: &Value) -> bool {
    match model["firmware"].as_str() {
        Some("roborock" | "rrInfo") => cfg!(feature = "roborock"),
        Some("viomi") => cfg!(feature = "viomi"),
        Some("dreame") => cfg!(feature = "dreame"),
        Some("midea") => cfg!(feature = "midea"),
        Some("mock") => cfg!(feature = "simulator"),
        family => panic!("unrecognized model firmware {family:?}"),
    }
}

fn main() {
    println!("cargo:rerun-if-changed=src/profiles.json");
    let mut registry: Value = serde_json::from_slice(include_bytes!("src/profiles.json"))
        .expect("invalid source registry");
    let mut source = registry["catalog"].take();
    let catalog = source.as_array_mut().expect("missing catalog");
    let mut remap = vec![None; catalog.len()];
    let mut selected = Vec::new();

    let models = registry["models"].as_array_mut().expect("missing models");
    models.retain(enabled);
    for model in models {
        for mode in ["standalone", "embedded"] {
            for index in model[mode].as_array_mut().expect("missing capabilities") {
                let old =
                    usize::try_from(index.as_u64().expect("invalid capability index")).unwrap();
                let new = remap[old].get_or_insert_with(|| {
                    let new = selected.len();
                    selected.push(catalog[old].take());
                    new
                });
                *index = Value::from(*new);
            }
        }
    }
    registry["catalog"] = Value::Array(selected);

    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("profiles.json");
    fs::write(path, serde_json::to_vec(&registry).unwrap()).unwrap();
}
