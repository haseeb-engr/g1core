// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! The whole agent on a simulated robot, used through its public interface.

use futures_util::{SinkExt, StreamExt};
use g1core::{api, config, contract::Topic, health, recorder, source, store::Store};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_tungstenite::tungstenite::Message;

async fn agent(fault: Option<source::sim::Fault>) -> (String, api::App) {
    let store = Arc::new(Store::default());
    let app = api::App {
        store: store.clone(),
        info: Arc::new(api::Info::new("test".into(), "0".into(), "simulation")),
        recorder: recorder::Handle::default(),
        clients: Arc::default(),
        downloads: Default::default(),
        cameras: source::sim::cameras().unwrap(),
        update: Default::default(),
        hands: Default::default(),
    };
    tokio::spawn(source::sim::run(store.clone(), fault));
    tokio::spawn(app.hands.clone().run(store.clone()));
    tokio::spawn(health::run(
        store,
        config::Limits::default(),
        app.recorder.clone(),
        app.clients.clone(),
        Default::default(),
        app.hands.clone(),
    ));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    let router = api::router(app.clone(), api::Entry::Local);
    tokio::spawn(async move { axum::serve(l, router).await });
    (addr, app)
}

async fn request(addr: &str, head: &str) -> String {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(format!("{head}\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out
}

#[tokio::test]
async fn subscribe_respects_topics_and_rates() {
    let (addr, _app) = agent(None).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/ws"))
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"subscribe": {"joints": 5, "battery": 1}}).to_string(),
    ))
    .await
    .unwrap();
    let (mut joints, mut others, start) = (0, 0, Instant::now());
    while start.elapsed() < Duration::from_secs(3) {
        let Ok(Some(Ok(Message::Text(t)))) =
            tokio::time::timeout(Duration::from_millis(500), ws.next()).await
        else {
            continue;
        };
        let v: Value = serde_json::from_str(&t).unwrap();
        match v["topic"].as_str().unwrap() {
            "joints" => {
                assert_eq!(v["data"]["q"].as_array().unwrap().len(), 29);
                joints += 1;
            }
            "battery" => others += 1,
            t => panic!("not subscribed to {t}"),
        }
    }
    assert!((13..=17).contains(&joints), "5 Hz for 3 s gave {joints}");
    assert!((2..=4).contains(&others), "1 Hz for 3 s gave {others}");
}

#[tokio::test]
async fn bad_message_gets_an_answer_and_keeps_the_connection() {
    let (addr, _app) = agent(None).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/ws"))
        .await
        .unwrap();
    ws.send(Message::text(r#"{"walk": 1}"#)).await.unwrap();
    let mut answer = None;
    while answer.is_none() {
        if let Message::Text(t) = ws.next().await.unwrap().unwrap() {
            answer = Some(t);
        }
    }
    assert!(answer.unwrap().contains("bad_request"));
    ws.send(Message::text(r#"{"subscribe":{"imu":20}}"#))
        .await
        .unwrap();
    assert!(ws.next().await.unwrap().is_ok());
}

#[tokio::test]
async fn nothing_can_be_written_and_foreign_pages_are_refused() {
    let (addr, _app) = agent(None).await;
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        for path in [
            "/v1/info",
            "/v1/topics/mode",
            "/v1/flight-records/x",
            "/anything",
        ] {
            let r = request(
                &addr,
                &format!("{method} {path} HTTP/1.1\r\nHost: localhost"),
            )
            .await;
            assert!(r.starts_with("HTTP/1.1 405"), "{method} {path}: {r}");
        }
    }
    let r = request(&addr, "GET /v1/info HTTP/1.1\r\nHost: evil.example").await;
    assert!(r.starts_with("HTTP/1.1 403"));
    let r = request(
        &addr,
        "GET /v1/info HTTP/1.1\r\nHost: localhost\r\nOrigin: http://evil.example",
    )
    .await;
    assert!(r.starts_with("HTTP/1.1 403"));
    let r = request(
        &addr,
        "GET /v1/flight-records/..%2Frobot_id HTTP/1.1\r\nHost: localhost",
    )
    .await;
    assert!(r.starts_with("HTTP/1.1 404"));
}

#[tokio::test]
async fn a_client_that_stops_reading_slows_nobody() {
    let (addr, app) = agent(None).await;
    let (mut stuck, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/ws"))
        .await
        .unwrap();
    stuck
        .send(Message::text(r#"{"subscribe":{"joints":100,"imu":100}}"#))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.clients.load(Ordering::Relaxed), 1);
    let before = app.store.latest(Topic::Joints).unwrap().seq;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let made = app.store.latest(Topic::Joints).unwrap().seq - before;
    assert!(made >= 35, "source slowed to {made} samples in 2 s");
    drop(stuck);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(app.clients.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn silence_becomes_a_critical_alert() {
    let store = Arc::new(Store::default());
    for n in [Topic::Joints, Topic::Imu] {
        store.publish(n, &json!({}));
    }
    tokio::spawn(health::run(
        store.clone(),
        config::Limits::default(),
        recorder::Handle::default(),
        Arc::default(),
        Default::default(),
        Default::default(),
    ));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let h: Value = store.get(Topic::Health).unwrap();
    assert_eq!(h["level"], "critical");
    assert!(
        h["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == "stale/joints"),
        "{h}"
    );
}

#[tokio::test]
async fn a_recording_replays_the_same_values() {
    let d = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::default());
    let cfg = config::Recorder {
        min_free_mb: 0,
        ..Default::default()
    };
    let (h, guard) = recorder::start(&store, d.path().into(), cfg, BTreeMap::new()).unwrap();
    let sim = tokio::spawn(source::sim::run(store.clone(), None));
    tokio::time::sleep(Duration::from_millis(600)).await;
    sim.abort();
    let last = store.latest(Topic::Joints).unwrap().data.get().to_owned();
    tokio::task::spawn_blocking(move || guard.finish())
        .await
        .unwrap();

    let steps = source::replay::load(&h.path(&h.list()[0].name).unwrap()).unwrap();
    let replayed = steps
        .iter()
        .rev()
        .find(|s| s.topic == Topic::Joints)
        .unwrap();
    assert_eq!(replayed.data.get(), last);
}

#[tokio::test]
async fn messages_carry_what_a_client_needs_to_judge_their_age() {
    let (addr, app) = agent(None).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let body =
        |r: String| -> Value { serde_json::from_str(r.split("\r\n\r\n").nth(1).unwrap()).unwrap() };
    let info = body(request(&addr, "GET /v1/info HTTP/1.0\r\nHost: localhost").await);
    let joints = body(request(&addr, "GET /v1/topics/joints HTTP/1.0\r\nHost: localhost").await);
    assert_eq!(joints["fresh"], true);
    let delay = joints["sent_ms"].as_u64().unwrap() - info["now_ms"].as_u64().unwrap();
    assert!(delay < 500, "both use one clock");
    let hand = body(
        request(
            &addr,
            "GET /v1/topics/hand_left HTTP/1.0\r\nHost: localhost",
        )
        .await,
    );
    assert_eq!(
        (&hand["fresh"], &hand["data"]),
        (&json!(false), &Value::Null)
    );
    drop(app);
}

#[tokio::test]
async fn a_topic_without_data_does_not_hold_up_the_others() {
    let (addr, _app) = agent(None).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/ws"))
        .await
        .unwrap();
    // No hands in the simulation; this rate means one message in 1000 s.
    ws.send(Message::text(
        json!({"subscribe": {"hand_left": 0.001, "joints": 20}}).to_string(),
    ))
    .await
    .unwrap();
    let mut joints = 0;
    let end = tokio::time::Instant::now() + Duration::from_secs(1);
    while let Ok(Some(Ok(m))) = tokio::time::timeout_at(end, ws.next()).await {
        joints += usize::from(m.is_text());
    }
    assert!(joints >= 17, "only {joints} messages");
}

#[tokio::test]
async fn the_camera_gives_single_and_moving_pictures() {
    let (addr, _app) = agent(None).await;
    let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
    s.write_all(b"GET /v1/camera.jpg HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut one = Vec::new();
    s.read_to_end(&mut one).await.unwrap();
    let at = one.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert!(one.starts_with(b"HTTP/1.0 200") && one[at..].starts_with(&[0xFF, 0xD8]));

    let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
    s.write_all(b"GET /v1/camera.mjpeg?fps=10 HTTP/1.0\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut many = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(2), s.read_to_end(&mut many)).await;
    let n = many.windows(6).filter(|w| w == b"X-Seq:").count();
    assert!(
        (15..=22).contains(&n),
        "{n} pictures in 2 s at 10 per second"
    );
}

#[tokio::test]
async fn every_camera_can_be_chosen() {
    let (addr, _app) = agent(None).await;
    let get = |path: &'static str| {
        let addr = addr.clone();
        async move {
            let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
            let r = format!("GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n");
            s.write_all(r.as_bytes()).await.unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).await.unwrap();
            String::from_utf8_lossy(&out).into_owned()
        }
    };
    let list = get("/v1/cameras").await;
    let list: Value = serde_json::from_str(list.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(
        (&list[0]["id"], &list[1]["id"]),
        (&json!("head"), &json!("usb-1-1"))
    );
    let ok = "HTTP/1.0 200";
    assert!(get("/v1/camera.jpg?camera=head").await.starts_with(ok));
    assert!(get("/v1/camera.jpg?camera=usb-1-1").await.starts_with(ok));
    for path in [
        "/v1/camera.jpg?camera=usb-9-9",
        "/v1/camera.mjpeg?camera=../etc",
    ] {
        assert!(get(path).await.starts_with("HTTP/1.0 404"), "{path}");
    }
}

#[tokio::test]
async fn an_assistant_can_look_where_the_camera_is_shared() {
    let (addr, _app) = agent(None).await;
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"look"}}"#;
    let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let head = format!(
        "POST /mcp HTTP/1.0\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(head.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    let r: Value = serde_json::from_str(out.split_once("\r\n\r\n").unwrap().1).unwrap();
    let c = &r["result"]["content"];
    assert_eq!(c[0]["mimeType"], "image/jpeg");
    assert!(c[0]["data"].as_str().unwrap().starts_with("/9j/"));
    let text = c[1]["text"].as_str().unwrap();
    assert!(
        text.contains("simulation") && text.contains("usb-1-1"),
        "{text}"
    );
}

#[tokio::test]
async fn an_adapter_brings_in_an_unknown_hand() {
    let (addr, app) = agent(None).await;
    let send = |side: &'static str, body: &'static str| {
        let addr = addr.clone();
        async move {
            let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
            let r = format!(
                "POST /v1/hands/{side} HTTP/1.0\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(r.as_bytes()).await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            out[9..12].to_owned()
        }
    };
    let good = r#"{"kind":"dex1","closed_pct":40,"temperature_c":61}"#;
    assert_eq!(send("left", good).await, "200");
    assert_eq!(send("middle", good).await, "404");
    assert_eq!(
        send("left", r#"{"kind":"dex1","closed_pct":400}"#).await,
        "422"
    );
    assert_eq!(
        send("left", r#"{"kind":"dex1","closed_pct":140}"#).await,
        "400"
    );
    for _ in 0..15 {
        assert_eq!(send("left", good).await, "200");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let h: Value = app.store.get_live(Topic::Hands).unwrap();
    assert_eq!(
        (&h["left"]["grip"], &h["right"]),
        (&json!("between"), &Value::Null)
    );
    let alerts = |h: Value| h["alerts"].to_string();
    assert!(alerts(app.store.get(Topic::Health).unwrap()).contains("hand_hot/left"));
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let h: Value = app.store.get_live(Topic::Hands).unwrap();
    assert!(h["left"].is_null());
    assert!(alerts(app.store.get(Topic::Health).unwrap()).contains("hand_silent/left"));
}
