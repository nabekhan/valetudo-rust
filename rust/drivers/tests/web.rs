use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
use tower::ServiceExt;
use valetudo_drivers::miio::{Config, upload_router};

#[tokio::test]
async fn gslb_signature_and_tcp_refusal() {
    let app = Config::new(77, [41; 16], [42; 16]).gslb_router();
    let response = app
        .clone()
        .oneshot(
            Request::get("/gslb?dm=ot.io.mi.com&timestamp=500")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    // Original JSON.stringify(info) and crypto.createHmac with synthetic key 0x2a.
    assert_eq!(
        body,
        json!({"info":{"host_list":[{"ip":"127.0.0.1","port":8053}],"enable":1},"timestamp":"500","sign":"F6CEAMfuyBlqP94TpJ5Ksit+tQsHVPZ4MVw3/fcySjs="})
    );
    let response = app
        .oneshot(
            Request::get("/gslb?dm=ott.io.mi.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    assert_eq!(
        to_bytes(response.into_body(), 256).await.unwrap(),
        "miio/tcp not implemented"
    );
}

fn put(path: &str, len: Option<usize>) -> Request<Body> {
    let mut request = Request::put(format!("/api/miio/fds_upload_handler{path}"));
    if let Some(len) = len {
        request = request.header(header::CONTENT_LENGTH, len);
    }
    request.body(Body::from(vec![1, 0, 255])).unwrap()
}

#[tokio::test]
async fn fds_extracts_path_query_and_binary_with_strict_size_limit() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let app = upload_router(move |upload| {
        tx.send(upload).unwrap();
        async {}
    });
    for (path, filename) in [("/map_1?index=1", Some("map_1")), ("?index=1", None)] {
        let response = app.clone().oneshot(put(path, Some(3))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(to_bytes(response.into_body(), 10).await.unwrap(), "OK");
        let file = rx.try_recv().unwrap();
        assert_eq!(file.filename.as_deref(), filename);
        assert_eq!(file.query["index"], "1");
        assert_eq!(&file.data[..], &[1, 0, 255]);
    }
    for len in [None, Some(4 * 1024 * 1024)] {
        let response = app.clone().oneshot(put("", len)).await.unwrap();
        assert_eq!(response.headers()[header::CONNECTION], "close");
    }
    for len in [2, 4] {
        let response = app.clone().oneshot(put("", Some(len))).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    assert!(rx.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn two_uploads_can_run_together_and_timeout_releases_slots() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let app = upload_router(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        std::future::pending()
    });
    let started = tokio::time::Instant::now();
    let mut tasks = vec![];
    for _ in 0..3 {
        tasks.push(tokio::spawn(app.clone().oneshot(put("", Some(3)))));
    }
    tokio::task::yield_now().await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    for task in tasks {
        let response = task.await.unwrap().unwrap();
        assert_eq!(response.headers()[header::CONNECTION], "close");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(started.elapsed(), Duration::from_secs(6));
}
