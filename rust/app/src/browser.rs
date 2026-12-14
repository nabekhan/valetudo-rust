//! Keep browser files under a dedicated static root, separate from settings.
use crate::Error;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

type Assets = &'static [(&'static str, &'static [u8])];
const BUNDLE: Assets = include!(concat!(env!("OUT_DIR"), "/browser.rs"));

pub(super) fn root(temporary: &Path) -> Result<PathBuf, Error> {
    if let Some(path) = env::var_os("VALETUDO_ASSETS") {
        return external(PathBuf::from(path));
    }
    if BUNDLE.is_empty() {
        // A standalone Cargo build can run the API before the UI is built.
        return Ok(Path::new(env!("CARGO_MANIFEST_DIR")).join("../browser/target/assets"));
    }
    unpack(temporary, BUNDLE)
}

/// Check both the current file and the directory used by atomic replacement.
/// A symlink inside the public tree can otherwise become a regular file on save.
pub(super) fn separate_settings(assets: &Path, settings: &Path) -> Result<(), Error> {
    let root = match assets.canonicalize() {
        Ok(root) => root,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let parent = settings
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut existing = parent;
    while !existing.try_exists()? {
        existing = existing
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
    }
    if existing.canonicalize()?.starts_with(&root)
        || (settings.try_exists()? && settings.canonicalize()?.starts_with(&root))
    {
        return Err("Configuration must be outside the browser asset directory".into());
    }
    Ok(())
}

/// Only the device entry point may create new private configuration directories.
pub(super) fn prepare_settings(assets: &Path, settings: &Path) -> Result<(), Error> {
    use std::os::unix::fs::DirBuilderExt;
    separate_settings(assets, settings)?;
    if let Some(parent) = settings.parent()
        && !parent.as_os_str().is_empty()
        && !parent.try_exists()?
    {
        if parent
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            return Err("Use a normalized path for new configuration directories".into());
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        separate_settings(assets, settings)?;
    }
    Ok(())
}

fn external(path: PathBuf) -> Result<PathBuf, Error> {
    if path.as_os_str().is_empty() || !path.join("index.html").is_file() {
        return Err(format!(
            "VALETUDO_ASSETS requires a directory containing index.html: {}",
            path.display()
        )
        .into());
    }
    Ok(path)
}

fn unpack(temporary: &Path, files: Assets) -> Result<PathBuf, Error> {
    // ServeDir handles ranges, conditional requests, MIME and streaming for
    // both sources. One extraction survives all generations of this process.
    let root = temporary.join("browser");
    fs::create_dir(&root)?;
    for (name, bytes) in files {
        let path = root.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_settings_directories_cannot_be_created_under_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("assets");
        fs::create_dir(&root).unwrap();
        let link = tmp.path().join("alias");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        for path in [
            root.join("a/b/settings"),
            link.join("a/b/settings"),
            tmp.path().join("missing/../assets/a/settings"),
        ] {
            assert!(prepare_settings(&root, &path).is_err());
        }
        assert!(!root.join("a").exists());
        let private = tmp.path().join("private/new/settings");
        prepare_settings(&root, &private).unwrap();
        assert!(private.parent().unwrap().is_dir());
    }

    #[test]
    fn override_requires_an_index_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        assert!(external(PathBuf::new()).is_err());
        assert!(external(path.clone()).is_err());
        fs::write(path.join("index.html"), "reference").unwrap();
        assert_eq!(external(path.clone()).unwrap(), path);
    }

    #[test]
    fn unpack_separates_settings_and_preserves_nested_bytes() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("config.json"), "{}").unwrap();
        let root = unpack(
            dir.path(),
            &[("index.html", b"home"), ("files/data", &[0, 255])],
        )
        .unwrap();
        assert!(!root.join("config.json").exists());
        assert_eq!(fs::read(root.join("files/data")).unwrap(), [0, 255]);
        assert_eq!(fs::read(root.join("index.html")).unwrap(), b"home");
        assert!(unpack(dir.path(), &[]).is_err());
    }
}
