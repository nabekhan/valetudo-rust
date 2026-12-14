use std::{env, fs, path::PathBuf};
fn main() {
    let path = "../../backend/lib/res/build_metadata.json";
    println!("cargo:rerun-if-changed={path}");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"));
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-env-changed=VALETUDO_REVISION");
    let metadata = if let Ok(revision) = env::var("VALETUDO_REVISION") {
        assert!(revision.len() == 40 && revision.bytes().all(|c| c.is_ascii_hexdigit()));
        let seconds: u64 = env::var("SOURCE_DATE_EPOCH")
            .expect("release timestamp")
            .parse()
            .expect("seconds");
        let ms = seconds.checked_mul(1000).expect("timestamp overflow");
        format!(r#"{{"commit":"{revision}","buildTimestamp":{ms}}}"#)
    } else {
        fs::read_to_string(path).unwrap_or_else(|_| "{}".to_owned())
    };
    fs::write(out.join("metadata.json"), metadata).expect("write metadata");
}
