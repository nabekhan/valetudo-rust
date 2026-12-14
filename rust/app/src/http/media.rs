//! Capability-gated media. Never interpret an HTTP parameter as a filename.
use super::{answer, routes::parameter};
use crate::{Backend, Server};
use axum::{
    body::Body,
    http::header,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::fs::File;
use tokio_util::io::ReaderStream;
#[cfg(any(feature = "dreame", feature = "midea"))]
use valetudo_drivers::live::Driver;
use valetudo_drivers::live::LiveRobot;
use valetudo_robot::ValetudoRobot;

const CAMERA: &str = "DuststreamingCapability";
#[cfg(any(feature = "dreame", feature = "midea"))]
const IMAGES: &str = "ObstacleImagesCapability";

pub(super) fn camera(server: &Server) -> Option<&LiveRobot> {
    match &server.backend {
        Backend::Live(robot) if robot.capabilities().contains(&CAMERA) => Some(robot),
        _ => None,
    }
}

pub(super) async fn disable(robot: &LiveRobot) {
    // KillswitchRouter ignores a missing binary and any uninstall error.
    let _ = robot.uninstall_camera().await;
}

pub(super) async fn stream(server: &Server) -> Response {
    let Some(robot) = camera(server) else {
        return super::not_found().await;
    };
    if server.services.lock().await.config()["duststreaming"]["enabled"] != true {
        return answer(403, Value::Null);
    }
    let stream = robot.subscribe_camera().await;
    let Ok(Some(mut rx)) = stream else {
        return answer(503, Value::Null);
    };
    let mut closed = server.closed.clone();
    let body = async_stream::stream! {
        loop {
            tokio::select! {
                _=closed.changed()=>break,
                packet=rx.recv()=>match packet {
                    Some(bytes)=>yield Ok::<_,std::convert::Infallible>(bytes),
                    None=>break,
                },
            }
        }
    };
    (
        [
            (header::CONTENT_TYPE, "video/MP2T"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(body),
    )
        .into_response()
}

#[cfg(any(test, feature = "dreame", feature = "midea"))]
fn image_path<'a>(map: &'a Value, id: &str) -> Option<&'a str> {
    map["entities"].as_array()?.iter().find(|entity| {
        entity["type"] == "obstacle"
            && entity["metaData"]["id"] == id
            && entity["metaData"].get("image").is_some()
    })?["metaData"]["image"]
        .as_str()
}

pub(super) async fn image(server: &Server, raw: &str) -> Response {
    let Ok(id) = parameter(raw) else {
        return answer(500, Value::Null);
    };
    server
        .limits
        .image()
        .respond(async {
            match read_image(server, id).await {
                Ok(Some((file, mime))) => inline(file, mime),
                Ok(None) => answer(404, Value::Null),
                Err(message) => answer(500, json!(message)),
            }
        })
        .await
}

fn inline(file: File, mime: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_DISPOSITION, "inline"),
        ],
        Body::from_stream(ReaderStream::new(file)),
    )
        .into_response()
}

#[cfg(not(any(feature = "dreame", feature = "midea")))]
async fn read_image(_: &Server, _: String) -> Result<Option<(File, &'static str)>, String> {
    Ok(None)
}

#[cfg(any(feature = "dreame", feature = "midea"))]
async fn read_image(server: &Server, id: String) -> Result<Option<(File, &'static str)>, String> {
    #[cfg(feature = "simulator")]
    let Backend::Live(robot) = &server.backend else {
        return Ok(None);
    };
    #[cfg(not(feature = "simulator"))]
    let Backend::Live(robot) = &server.backend;
    if server.services.lock().await.config()["embedded"] != true {
        return Ok(None);
    }
    let Some(cap) = robot.capability_profile(IMAGES) else {
        return Ok(None);
    };
    let mime = if cap.properties["fileFormat"] == "png" {
        "image/png"
    } else {
        "image/jpeg"
    };
    let handle = robot.clone();
    let enabled =
        tokio::task::spawn_blocking(move || handle.execute(IMAGES, "isEnabled", json!([])))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    if enabled != true {
        return Ok(None);
    }
    let snapshot = robot.snapshot();
    let Some(path) = image_path(&snapshot.map, &id).map(str::to_owned) else {
        return Ok(None);
    };
    // Validate on the driver, perform file I/O off its command thread.
    let path: Option<String> = robot
        .with_driver(move |driver| {
            let valid = |name: &str| Ok(name.to_owned());
            match driver {
                #[cfg(feature = "midea")]
                Driver::Midea(r) => r.obstacle_image(&path, valid).map_err(|e| e.to_string()),
                #[cfg(feature = "dreame")]
                Driver::Dreame(r) => r.obstacle_image(&path, valid).map_err(|e| e.to_string()),
                #[cfg(any(feature = "roborock", feature = "viomi"))]
                _ => Ok::<_, String>(None),
            }
        })
        .await
        .map_err(|e| e.to_string())??;
    let Some(path) = path else { return Ok(None) };
    let Some(device) = server.device.as_ref().cloned() else {
        return Ok(None);
    };
    match tokio::task::spawn_blocking(move || device.open_image(&path))
        .await
        .map_err(|e| e.to_string())?
    {
        Ok(file) => Ok(Some((File::from_std(file), mime))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "Unexpected error while trying to read obstacle image: {e}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn image_ids_only_resolve_obstacles_and_files_stream_verbatim() {
        let map = json!({"entities":[{"type":"charger_location","metaData":{"id":"A","image":"other"}},{"type":"obstacle","metaData":{"id":"A","image":"/data/record/2.jpg"}}]});
        assert_eq!(image_path(&map, "A"), Some("/data/record/2.jpg"));
        assert_eq!(image_path(&map, "/data/record/2.jpg"), None);
        let mut file = tempfile::tempfile().unwrap();
        use std::io::{Seek, Write};
        let binary = b"\xff\xd8\x00\x80\xff\xd9";
        file.write_all(binary).unwrap();
        file.rewind().unwrap();
        let res = inline(File::from_std(file), "image/jpeg");
        assert_eq!(res.headers()[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(res.headers()[header::CONTENT_DISPOSITION], "inline");
        assert_eq!(
            &axum::body::to_bytes(res.into_body(), 10).await.unwrap()[..],
            binary
        );
    }
}
