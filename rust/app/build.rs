use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    process::Command,
};

fn bundle() -> io::Result<()> {
    println!("cargo:rerun-if-env-changed=VALETUDO_EMBED_UI");
    let out = env::var_os("OUT_DIR").expect("Cargo build directory");
    let mut output = fs::File::create(Path::new(&out).join("browser.rs"))?;
    writeln!(output, "&[")?;
    if env::var("VALETUDO_EMBED_UI").as_deref() == Ok("1") {
        let root = Path::new("../browser/target/assets");
        println!("cargo:rerun-if-changed={}", root.display());
        for name in [
            "index.html",
            "valetudo.js",
            "valetudo_bg.wasm",
            "shell.css",
            "fonts.css",
        ] {
            if !root.join(name).is_file() {
                return Err(io::Error::other(format!(
                    "Missing {name}. Run sh rust/browser/build.sh first."
                )));
            }
        }
        let root = root.canonicalize()?;
        include_directory(&root, &root, &mut output)?;
    }
    writeln!(output, "]")
}

fn include_directory(root: &Path, dir: &Path, output: &mut fs::File) -> io::Result<()> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            include_directory(root, &path, output)?;
        } else if kind.is_file() {
            let name = path.strip_prefix(root).expect("entry below browser root");
            writeln!(output, "({name:?}, include_bytes!({path:?})),")?;
        } else {
            return Err(io::Error::other(format!(
                "Unexpected browser asset {path:?}"
            )));
        }
    }
    Ok(())
}

fn main() {
    bundle().expect("generate Rust browser asset list");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let egg = repo.join("backend/lib/webserver/middlewares/res/egg_term.html");
    println!("cargo:rerun-if-changed={}", egg.display());
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rerun-if-env-changed=VALETUDO_REVISION");
    let modified = if let Ok(epoch) = env::var("SOURCE_DATE_EPOCH") {
        std::time::Duration::from_secs(epoch.parse().expect("SOURCE_DATE_EPOCH seconds"))
    } else {
        fs::metadata(&egg)
            .and_then(|m| m.modified())
            .expect("bundled egg terminal")
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
    };
    println!("cargo:rustc-env=VALETUDO_EGG_MTIME={}", modified.as_nanos());
    let id = env::var("VALETUDO_REVISION").unwrap_or_else(|_| {
        Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&repo)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_else(|| "unknown".into())
    });
    println!("cargo:rustc-env=VALETUDO_COMMIT={}", id.trim());
    let head = repo.join(".git/HEAD");
    println!("cargo:rerun-if-changed={}", head.display());
    if let Ok(content) = fs::read_to_string(head)
        && let Some(reference) = content.trim().strip_prefix("ref: refs/")
    {
        println!(
            "cargo:rerun-if-changed={}",
            repo.join(".git/refs").join(reference).display()
        );
    }
}
