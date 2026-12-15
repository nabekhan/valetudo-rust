use super::*;
use crate::miio;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use std::{net::Ipv4Addr, path::PathBuf};
use tower::ServiceExt;

#[tokio::test]
async fn cloud_route_replay() {
    let dir = std::env::var_os("VALETUDO_CLOUD_REPLAY").map(PathBuf::from);
    let rows: Vec<Value> = match &dir {
        Some(dir) => {
            serde_json::from_slice(&std::fs::read(dir.join("cloud.json")).unwrap()).unwrap()
        }
        None => vec![
            json!({"index":0,"service":"MSmartDummycloud","method":"POST","path":"/v1/dev2pro/m7/map/list/front%20room","host":"fixture.invalid","body":{"data":[2,3]}}),
        ],
    };
    let (tx, mut rx) = mpsc::channel(8);
    let cloud = routes(
        Registration {
            certificate_pem: "fixture".into(),
            private_key: "fixture".into(),
        },
        tx,
    )
    .layer(Extension(SocketAddr::from((Ipv4Addr::LOCALHOST, 10000))));
    let ota = ota_routes();
    let gslb = miio::gslb_router(Ipv4Addr::LOCALHOST, 8053, [0; 16]);
    let (send, mut uploads) = mpsc::channel(8);
    let fds = miio::upload_router(move |u| {
        let send = send.clone();
        async move {
            send.send(json!([
                "fds",
                u.filename,
                u.query,
                std::str::from_utf8(&u.data).unwrap()
            ]))
            .await
            .unwrap()
        }
    });
    let mut output = vec![];
    for row in rows {
        let router = match row["service"].as_str().unwrap() {
            "MSmartDummycloud" => &cloud,
            "MideaValetudoRobot" => &ota,
            "MiioValetudoRobot" => &gslb,
            "fds" => &fds,
            _ => panic!("unknown fixture service"),
        };
        let payload = if row["body"].is_null() {
            String::new()
        } else {
            row["body"].to_string()
        };
        let req = Request::builder()
            .method(row["method"].as_str().unwrap())
            .uri(row["path"].as_str().unwrap())
            .header("content-type", "application/json")
            .header("host", row["host"].as_str().unwrap())
            .header("nonce", "fixture")
            .header("content-length", payload.len())
            .body(Body::from(payload))
            .unwrap();
        let res = router.clone().oneshot(req).await.unwrap();
        let status = res.status().as_u16();
        let json_type = res
            .headers()
            .get("content-type")
            .is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
        let bytes = to_bytes(res.into_body(), 65536).await.unwrap();
        let data: Value = if json_type {
            serde_json::from_slice(&bytes).unwrap()
        } else {
            json!(std::str::from_utf8(&bytes).unwrap())
        };
        let mut events = vec![];
        while let Ok(e) = rx.try_recv() {
            events.push(match e {
                Event::Upload(name, v) => json!(["upload", name, v]),
                Event::Tracking(k, v) => json!(["tracking", k, v]),
                _ => panic!("unexpected notification"),
            });
        }
        while let Ok(upload) = uploads.try_recv() {
            events.push(upload)
        }
        output.push(json!({"index":row["index"],"status":status,"data":data,"events":events}));
    }
    if let Some(dir) = dir {
        std::fs::write(
            dir.join("cloud-rust.json"),
            serde_json::to_vec(&output).unwrap(),
        )
        .unwrap();
    } else {
        assert_eq!(output[0]["status"], 200);
        assert_eq!(output[0]["events"][0][1], "front room");
    }
}
