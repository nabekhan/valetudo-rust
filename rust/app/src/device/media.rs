//! Firmware I/O is selectable only in the administrator's device document.
use super::{Device, LinuxInfo, LinuxWifi};
use crate::{Error, Value};
use std::{fs::File, io, path::Path};

impl Device {
    pub(super) fn parse_embedded(mut value: Value, root: Option<&Path>) -> Result<Self, Error> {
        let mut flag = |key| -> Result<bool, Error> {
            match value.as_object_mut().and_then(|m| m.remove(key)) {
                Some(Value::Bool(true)) if root.is_none() => {
                    Err("Firmware storage requires Linux".into())
                }
                Some(Value::Bool(enabled)) => Ok(enabled),
                None => Ok(false),
                _ => Err("Invalid firmware storage flag".into()),
            }
        };
        let images = flag("linuxObstacleImages")?;
        #[cfg(feature = "midea")]
        let rooms = flag("linuxRooms")?;
        #[cfg(feature = "midea")]
        let speaker = flag("linuxSpeaker")?;
        let mut device = Self::parse_with_sources(value, LinuxWifi::system, LinuxInfo::system)?;
        if images && !device.images.is_empty() {
            return Err("Cannot mix firmware and snapshot images".into());
        }
        device.linux_images = images;
        #[cfg(feature = "midea")]
        if rooms {
            if device
                .rooms
                .get_mut()
                .map_err(|_| "Room store poisoned")?
                .is_some()
            {
                return Err("Cannot mix firmware and snapshot rooms".into());
            }
            device.room_root = root.map(Path::to_owned);
        }
        #[cfg(feature = "midea")]
        {
            device.linux_speaker = speaker;
        }
        Ok(device)
    }

    // Driver and map have already approved the path. Never follow symlinks
    // or block the worker opening a FIFO substituted for an image.
    pub(crate) fn open_image(&self, path: &str) -> io::Result<File> {
        if self.linux_images {
            return open_under(Path::new("/"), path);
        }
        self.images
            .get(path)
            .ok_or(io::ErrorKind::NotFound)?
            .reopen()
    }
}

fn open_under(root: &Path, path: &str) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let mut file = File::open(root)?;
    for part in path
        .strip_prefix('/')
        .ok_or(io::ErrorKind::InvalidInput)?
        .split('/')
    {
        if matches!(part, "" | "." | "..") {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        file = openat(
            &file,
            part,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
    }
    let meta = file.metadata()?;
    use std::os::unix::fs::MetadataExt;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

#[cfg(feature = "midea")]
pub(super) const ROOMS: &str = "oem/slam/room_cfg02.settings";

#[cfg(feature = "midea")]
pub(super) fn open_rooms(root: &Path) -> io::Result<File> {
    open_under(root, &format!("/{ROOMS}"))
}

#[cfg(feature = "midea")]
pub(super) fn load_rooms(root: &Path) -> io::Result<Option<Value>> {
    use std::io::Read;
    let file = match open_rooms(root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let mut bytes = Vec::new();
    const MAX: u64 = 4 * 1024 * 1024;
    file.take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

#[cfg(feature = "midea")]
pub(super) async fn play_sound(program: &Path) -> io::Result<()> {
    use std::{process::Stdio, time::Duration};
    let status = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new(program)
            .arg("/oem/sound/2.mp3")
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin:/usr/local/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status(),
    )
    .await??;
    if !status.success() {
        return Err(io::Error::other("Speaker test failed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, io::Read, os::unix::fs::symlink};
    #[test]
    fn firmware_images_are_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("record")).unwrap();
        fs::write(root.join("record/1.jpg"), b"image").unwrap();
        let mut bytes = Vec::new();
        open_under(root, "/record/1.jpg")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"image");
        symlink("1.jpg", root.join("record/2.jpg")).unwrap();
        symlink("record", root.join("alias")).unwrap();
        for path in [
            "/alias/1.jpg",
            "/record/2.jpg",
            "/record/../record/1.jpg",
            "/record",
        ] {
            assert!(open_under(root, path).is_err());
        }
        let config = json!({"files":{},"linuxObstacleImages":true});
        assert!(Device::parse_fixture(config.clone()).is_err());
        assert!(Device::parse_embedded(config, None).is_err());
    }

    #[cfg(feature = "midea")]
    #[test]
    fn rooms_survive_a_fresh_device() {
        use super::super::{RoomStore, Rooms};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("oem/slam")).unwrap();
        let config = json!({"files":{},"linuxRooms":true});
        assert!(Device::parse_fixture(config.clone()).is_err());
        let boot = || {
            Rooms(
                Device::parse_embedded(config.clone(), Some(root))
                    .unwrap()
                    .into(),
            )
        };
        assert_eq!(boot().load().unwrap(), None);
        let path = root.join("oem/slam/room_cfg02.settings");
        fs::write(&path, r#"{"map":2,"rooms":[]}"#).unwrap();
        let mut doc = boot().load().unwrap().unwrap();
        doc["rooms"] = json!([{"name":"Kitchen"}]);
        boot().replace(&doc).unwrap();
        assert_eq!(boot().load().unwrap(), Some(doc.clone()));
        fs::rename(&path, root.join("other")).unwrap();
        symlink(root.join("other"), &path).unwrap();
        assert!(boot().load().is_err());
        assert!(boot().replace(&doc).is_err());
    }

    #[cfg(feature = "midea")]
    #[tokio::test]
    async fn speaker_uses_only_the_firmware_sample() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("fake-player");
        fs::write(
            &program,
            r#"#!/bin/sh
test "$#" = 1 && test "$1" = /oem/sound/2.mp3
"#,
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        play_sound(&program).await.unwrap();
        assert!(Device::parse_fixture(json!({"files":{},"linuxSpeaker":true})).is_err());
    }
}
