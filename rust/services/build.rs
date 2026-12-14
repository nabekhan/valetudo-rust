use std::{env, fs, path::PathBuf};
fn main() {
    let path = "../../backend/lib/res/build_metadata.json";
    println!("cargo:rerun-if-changed={path}");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"));
    let metadata = fs::read_to_string(path).unwrap_or_else(|_| "{}".to_owned());
    fs::write(out.join("metadata.json"), metadata).expect("write metadata");
}
