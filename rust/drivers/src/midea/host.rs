use super::*;

/// Host boundary for /oem/slam/room_cfg02.settings. The host must preserve
/// ownership and permissions when replacing a document atomically.
pub trait RoomStore: Send + Sync {
    fn load(&self) -> std::io::Result<Option<Value>>;
    fn replace(&self, document: &Value) -> std::io::Result<()>;
}
type Playback = std::pin::Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>>;
pub(super) type Speaker = Box<dyn Fn() -> Playback + Send + Sync>;
impl Midea {
    pub fn set_room_store(&mut self, store: impl RoomStore + 'static) {
        self.rooms = Some(Box::new(store));
        self.refresh_rooms();
    }
    pub(super) fn refresh_rooms(&mut self) {
        if self.embedded
            && let Some(store) = &self.rooms
        {
            let doc = store.load().ok().flatten().unwrap_or_default();
            let mut rooms = json!({});
            if let Some(list) = doc["rooms"].as_array() {
                for room in list {
                    rooms[text(&room["id"])] = json!({"material":room["groundMaterialType"].as_u64().unwrap_or(0),"name":room["name"]});
                }
            }
            self.parser.rooms = rooms;
        }
    }
    pub(super) fn rename_room(&mut self, id: &str, name: &str) -> Result<()> {
        if !self.embedded {
            return Err(Error::Invalid("Only possible when embedded"));
        }
        let store = self.rooms.as_ref().ok_or(Error::Host("room metadata"))?;
        let mut doc = store
            .load()
            .map_err(|_| Error::Invalid("Could not read room metadata"))?
            .ok_or(Error::Invalid("Missing room metadata"))?;
        let room = doc["rooms"]
            .as_array_mut()
            .and_then(|rooms| rooms.iter_mut().find(|r| text(&r["id"]) == id))
            .ok_or_else(|| Error::Rejected(format!("Room {id} not found")))?;
        room["name"] = json!(name);
        store.replace(&doc)?;
        self.refresh_rooms();
        Ok(())
    }
    pub fn set_speaker(&mut self, play: impl Fn() -> std::io::Result<()> + Send + Sync + 'static) {
        self.set_speaker_async(move || std::future::ready(play()))
    }
    pub fn set_speaker_async<F>(&mut self, play: impl Fn() -> F + Send + Sync + 'static)
    where
        F: Future<Output = std::io::Result<()>> + Send + 'static,
    {
        self.speaker = Some(Box::new(move || Box::pin(play())))
    }
    pub fn check_resources(&mut self, exists: impl FnOnce(&str) -> bool) {
        if self.embedded
            && self.profile.implementation.starts_with("MideaJ15")
            && !exists("/userdata/ai_models/cod-detect-large.bin")
        {
            self.updates.push(Update::MissingResource {
                id: "midea_ai_model",
                message: "The large obstacle detection AI model is missing.",
            })
        }
    }
    pub fn obstacle_image<T>(
        &self,
        path: &str,
        open: impl FnOnce(&str) -> std::io::Result<T>,
    ) -> Result<Option<T>> {
        if self.capability("ObstacleImagesCapability").is_none() {
            return Err(Error::Invalid("No obstacle images capability"));
        }
        if !path
            .strip_prefix("/userdata/aiimgs/")
            .and_then(|s| s.strip_suffix(".jpg"))
            .is_some_and(|s| !s.is_empty() && !s.contains(['/', '\0']))
        {
            return Ok(None);
        }
        match open(path) {
            Ok(image) => Ok(Some(image)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::Rejected(format!(
                "Unexpected error while trying to read obstacle image: {e}"
            ))),
        }
    }
    pub fn set_camera_host(&mut self, host: impl CameraHost + 'static) -> Result<()> {
        let cap = self
            .capability("DuststreamingCapability")
            .ok_or(Error::Invalid("Model has no DuststreamingCapability"))?;
        let height = if cap.properties["height"] == 400 {
            "400"
        } else {
            "480"
        };
        self.camera = Some(Camera::with_args(
            host,
            vec![
                "--platform",
                "midea_rk3566",
                "--device",
                "/dev/video5",
                "--width",
                "640",
                "--height",
                height,
                "--framerate",
                "30",
                "--bitrate",
                "1000000",
                "--host",
                "127.127.127.127",
                "--port-ts",
                "12727",
            ],
        ));
        Ok(())
    }
    pub(crate) fn take_independent_camera(&mut self) -> Option<Camera> {
        self.camera.take_if(|camera| camera.independent())
    }
    pub fn camera(&mut self) -> Option<&mut Camera> {
        self.camera.as_mut()
    }
    pub(super) fn camera_command(
        &mut self,
        cap: &CapabilityProfile,
        method: &str,
    ) -> Result<Value> {
        Camera::command(self.camera.as_mut(), cap, method).ok_or_else(|| {
            if method == "selfDestruct" {
                Error::Host("Duststreamer")
            } else {
                Error::Unsupported(cap.name.clone(), method.into())
            }
        })
    }
}

/// File-backed room metadata on embedded Unix hosts. The caller chooses the
/// path explicitly. A failed write leaves the original document in place.
#[cfg(unix)]
impl RoomStore for std::path::PathBuf {
    fn load(&self) -> std::io::Result<Option<Value>> {
        match std::fs::read(self) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(std::io::Error::other),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn replace(&self, document: &Value) -> std::io::Result<()> {
        use std::{
            fs,
            io::Write,
            os::unix::fs::{MetadataExt, OpenOptionsExt, chown},
        };
        let original = fs::metadata(self)?;
        let path = self.with_file_name(format!(".room-{}.tmp", uuid::Uuid::new_v4()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(document)?)?;
            let metadata = file.metadata()?;
            if metadata.uid() != original.uid() || metadata.gid() != original.gid() {
                chown(&path, Some(original.uid()), Some(original.gid()))?;
            }
            file.set_permissions(original.permissions())?;
            file.sync_all()?;
            fs::rename(&path, self)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&path);
        }
        result
    }
}
