// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Access over the network, through a real encrypted connection on "lo".

use futures_util::{SinkExt, StreamExt};
use g1core::{access::Access, api, config::Read, net, recorder, source, store::Store};
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::{self, pki_types::pem::PemObject, pki_types::CertificateDer};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

struct Agent {
    dir: tempfile::TempDir,
    port: u16,
    access: Arc<Access>,
}

async fn agent() -> Agent {
    agent_for(Read::Paired).await
}

async fn agent_for(read: Read) -> Agent {
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let store = Arc::new(Store::default());
    tokio::spawn(source::sim::run(store.clone(), None));
    let app = api::App {
        store,
        info: Arc::new(api::Info::new("test".into(), "0".into(), "simulation")),
        recorder: recorder::Handle::default(),
        clients: Arc::default(),
        downloads: Default::default(),
        cameras: source::sim::cameras().unwrap(),
        update: Default::default(),
        hands: Default::default(),
    };
    let access = Arc::new(Access::new(dir.path()));
    tokio::spawn(net::run(
        app,
        access.clone(),
        dir.path().into(),
        net::Door {
            interface: "lo".into(),
            port,
            read,
            camera: false,
            main: true,
        },
        None,
        Default::default(),
    ));
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return Agent { dir, port, access };
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("not listening");
}

/// Trusts exactly the robot's own certificate, as a paired program does.
async fn tls(
    a: &Agent,
    cert_from: &Path,
) -> std::io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
    #[derive(Debug)]
    struct Exactly(CertificateDer<'static>, Arc<rustls::crypto::CryptoProvider>);
    impl rustls::client::danger::ServerCertVerifier for Exactly {
        fn verify_server_cert(
            &self,
            end: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &rustls::pki_types::ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            if *end == self.0 {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            } else {
                Err(rustls::Error::General("another certificate".into()))
            }
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Err(rustls::Error::General("TLS 1.3 only".into()))
        }
        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(
                m,
                c,
                d,
                &self.1.signature_verification_algorithms,
            )
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.1.signature_verification_algorithms.supported_schemes()
        }
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cert = CertificateDer::from_pem_file(cert_from.join("tls.crt")).unwrap();
    let cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Exactly(cert, provider)))
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", a.port)).await?;
    tokio_rustls::TlsConnector::from(Arc::new(cfg))
        .connect("g1core".try_into().unwrap(), tcp)
        .await
}

async fn request(a: &Agent, line: &str, headers: &str, body: &str) -> (u16, String) {
    let mut s = tls(a, a.dir.path()).await.unwrap();
    let text = format!(
        "{line} HTTP/1.1\r\nHost: robot:{}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        a.port,
        body.len()
    );
    s.write_all(text.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    let out = String::from_utf8(out).unwrap();
    (out[9..12].parse().unwrap(), out)
}

async fn pair(a: &Agent, code: &str, browser: bool) -> (u16, String) {
    let body = serde_json::json!({"code": code, "browser": browser}).to_string();
    request(
        a,
        "POST /v1/pair",
        "Content-Type: application/json\r\n",
        &body,
    )
    .await
}

fn json(answer: &str) -> Value {
    serde_json::from_str(answer.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

#[tokio::test]
async fn nothing_is_shown_without_login() {
    let a = agent().await;
    for path in [
        "info",
        "topics",
        "topics/battery",
        "recordings",
        "recordings/x",
        "ws",
        "nonsense",
    ] {
        for h in [
            "",
            "Authorization: Bearer wrong\r\n",
            "Cookie: __Host-g1core=wrong\r\n",
            "Authorization: Bearer \r\n",
        ] {
            let (code, _) = request(&a, &format!("GET /v1/{path}"), h, "").await;
            assert_eq!(code, 401, "{path} with {h:?}");
        }
    }
    let (code, s) = request(&a, "GET /v1/session", "", "").await;
    assert_eq!((code, &json(&s)["logged_in"]), (200, &Value::Bool(false)));
    // Unencrypted requests get no answer.
    let mut tcp = TcpStream::connect(("127.0.0.1", a.port)).await.unwrap();
    tcp.write_all(b"GET /v1/session HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = tcp.read_to_end(&mut out).await;
    assert!(!String::from_utf8_lossy(&out).contains("HTTP"));
}

#[tokio::test]
async fn a_program_pairs_once_and_loses_access_when_revoked() {
    let a = agent().await;
    assert_eq!(pair(&a, "AAAA-AAAA-AAAA", false).await.0, 403);
    let code = a.access.create_code("Anna", 1).unwrap();
    let (status, answer) = pair(&a, &code, false).await;
    assert_eq!(status, 200);
    let token = json(&answer)["token"].as_str().unwrap().to_owned();
    assert_eq!(
        pair(&a, &code, false).await.0,
        403,
        "a code must not work twice"
    );

    let auth = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(request(&a, "GET /v1/info", &auth, "").await.0, 200);
    let foreign = format!("{auth}Origin: https://evil.example\r\n");
    assert_eq!(request(&a, "GET /v1/info", &foreign, "").await.0, 403);

    let mut r = format!("ws://robot:{}/v1/ws", a.port)
        .into_client_request()
        .unwrap();
    r.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::client_async(r, tls(&a, a.dir.path()).await.unwrap())
        .await
        .unwrap();
    ws.send(Message::text(r#"{"subscribe":{"joints":20}}"#))
        .await
        .unwrap();
    assert!(ws.next().await.unwrap().is_ok());

    let mut kinds = vec![];
    let until = tokio::time::Instant::now() + Duration::from_secs(7);
    while let Ok(m) = tokio::time::timeout_at(until, ws.next()).await {
        match m {
            Some(Ok(m)) => kinds.push(m.is_text()),
            other => panic!(
                "a valid stream ended after {} messages: {other:?}",
                kinds.len()
            ),
        }
    }
    let texts = kinds.iter().filter(|t| **t).count();
    assert!((130..=150).contains(&texts), "20 Hz for 7 s gave {texts}");

    let id = a.access.list().unwrap()[0].id.clone();
    a.access.revoke(&id).unwrap();
    assert_eq!(request(&a, "GET /v1/info", &auth, "").await.0, 401);
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = ws.next().await {}
    })
    .await;
    assert!(
        ended.is_ok(),
        "an open stream must end after the access is withdrawn"
    );
}

#[tokio::test]
async fn a_browser_gets_a_cookie_that_scripts_cannot_read() {
    let a = agent().await;
    let code = a.access.create_code("Ben", 1).unwrap();
    let (status, answer) = pair(&a, &code, true).await;
    assert_eq!(status, 200);
    assert!(json(&answer).get("token").is_none());
    let line = answer
        .lines()
        .find(|l| l.to_lowercase().starts_with("set-cookie:"))
        .unwrap();
    for part in [
        "__Host-g1core=",
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
        "Path=/",
    ] {
        assert!(line.contains(part), "{line}");
    }
    let cookie = format!(
        "Cookie: {}\r\n",
        line.split_once(": ").unwrap().1.split(';').next().unwrap()
    );
    assert_eq!(
        request(&a, "GET /v1/topics/battery", &cookie, "").await.0,
        200
    );
    assert_eq!(request(&a, "POST /v1/logout", &cookie, "").await.0, 200);
    assert_eq!(
        request(&a, "GET /v1/topics/battery", &cookie, "").await.0,
        401
    );
    assert!(a.access.list().unwrap().is_empty());
}

#[tokio::test]
async fn another_robot_is_recognised() {
    let (a, b) = (agent().await, agent().await);
    assert!(tls(&a, a.dir.path()).await.is_ok());
    assert!(tls(&a, b.dir.path()).await.is_err());
}

#[tokio::test]
async fn silent_connections_do_not_lock_others_out() {
    let a = agent().await;
    let mut idle = vec![];
    for _ in 0..20 {
        idle.push(TcpStream::connect(("127.0.0.1", a.port)).await.unwrap());
    }
    assert_eq!(request(&a, "GET /v1/session", "", "").await.0, 200);
}

#[tokio::test]
async fn strangers_are_cut_off_but_paired_connections_stay() {
    let a = agent().await;
    let code = a.access.create_code("Anna", 1).unwrap();
    let token = json(&pair(&a, &code, false).await.1)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let (mut stranger, mut friend) = (
        tls(&a, a.dir.path()).await.unwrap(),
        tls(&a, a.dir.path()).await.unwrap(),
    );
    let ask = |auth: &str| {
        format!(
            "GET /v1/session HTTP/1.1\r\nHost: r:{}\r\n{auth}\r\n",
            a.port
        )
        .into_bytes()
    };
    let friend_ask = ask(&format!("Authorization: Bearer {token}\r\n"));
    let (mut buf, mut cut_after) = ([0u8; 4096], None);
    let t0 = std::time::Instant::now();
    while t0.elapsed() < Duration::from_secs(34) {
        if cut_after.is_none() {
            let alive = stranger.write_all(&ask("")).await.is_ok()
                && matches!(stranger.read(&mut buf).await, Ok(n) if n > 0);
            if !alive {
                cut_after = Some(t0.elapsed().as_secs());
            }
        }
        friend.write_all(&friend_ask).await.unwrap();
        assert!(
            friend.read(&mut buf).await.unwrap() > 0,
            "the paired connection was cut"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(matches!(cut_after, Some(29..=32)), "{cut_after:?}");
}

#[tokio::test]
async fn an_unusable_interface_is_reported_and_tried_again() {
    let d = tempfile::tempdir().unwrap();
    let note = net::Note::default();
    let app = api::App {
        store: Arc::default(),
        info: Arc::new(api::Info::new("t".into(), "0".into(), "simulation")),
        recorder: recorder::Handle::default(),
        clients: Arc::default(),
        downloads: Default::default(),
        cameras: source::sim::cameras().unwrap(),
        update: Default::default(),
        hands: Default::default(),
    };
    let access = Arc::new(Access::new(d.path()));
    tokio::spawn(net::run(
        app,
        access,
        d.path().into(),
        net::Door {
            interface: "eth0".into(),
            port: 1,
            read: Read::Open,
            camera: false,
            main: true,
        },
        Some("eth0".into()),
        note.clone(),
    ));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(note
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .contains("internal network"));
}

#[tokio::test]
async fn open_reading_shows_data_and_changes_nothing() {
    let a = agent_for(Read::Open).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let ask = async |line: &str, host: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", a.port)).await.unwrap();
        s.write_all(
            format!("{line} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out[9..12].parse::<u16>().unwrap()
    };
    let me = format!("127.0.0.1:{}", a.port);
    assert_eq!(ask("GET /v1/topics/battery", &me).await, 200);
    assert_eq!(ask("GET /v1/topics/battery", "evil.example").await, 403);
    // Pictures can show people: not without the owner's explicit wish.
    assert_eq!(ask("GET /v1/camera.jpg", &me).await, 403);
    assert_eq!(ask("GET /v1/cameras", &me).await, 403);
    assert_eq!(ask("GET /v1/camera.mjpeg", &me).await, 403);
    // Everybody sees that there is an update; nobody can start it here.
    assert_eq!(ask("GET /v1/update", &me).await, 200);
    assert_eq!(ask("POST /v1/update", &me).await, 405);
    assert_eq!(ask("POST /v1/update/file", &me).await, 405);
    assert_ne!(ask("POST /v1/hands/left", &me).await, 200);
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        for path in [
            "/v1/pair",
            "/v1/logout",
            "/v1/info",
            "/v1/topics/mode",
            "/v1/anything",
        ] {
            assert_eq!(
                ask(&format!("{method} {path}"), &me).await,
                405,
                "{method} {path}"
            );
        }
    }
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{me}/v1/ws"))
        .await
        .unwrap();
    ws.send(Message::text(r#"{"subscribe":{"joints":20}}"#))
        .await
        .unwrap();
    assert!(ws.next().await.unwrap().is_ok());
}

/// Every tool an assistant can call must only read. Adding one here is a
/// decision about safety, not only a change of a test.
#[tokio::test]
async fn assistants_can_look_but_have_no_tool_that_acts() {
    let a = agent_for(Read::Open).await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let ask = async |extra: &str, body: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", a.port)).await.unwrap();
        let head = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            a.port, body.len()
        );
        s.write_all(head.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        let body = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
        (head[9..12].parse::<u16>().unwrap(), body)
    };
    let (_, r) = ask("", r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).await;
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["get_status", "read_topic", "list_flight_records"]);
    assert!(tools
        .iter()
        .all(|t| t["annotations"]["readOnlyHint"] == true));

    let (_, r) = ask(
        "",
        r#"{"jsonrpc":"2.0","id":"x","method":"tools/call","params":{"name":"get_status"}}"#,
    )
    .await;
    let status: serde_json::Value =
        serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(r["id"], "x");
    assert_eq!(status["source"], "simulation");
    assert!(status["battery"]["charge_pct"].is_number() && status["hands"].is_null());

    let (_, r) = ask(
        "",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"move"}}"#,
    )
    .await;
    assert_eq!(r["error"]["code"], -32602);
    let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert_eq!(ask("", note).await.0, 202);
    assert_eq!(ask("", "[]").await.0, 400);
    assert_eq!(ask("Origin: http://evil.example\r\n", note).await.0, 403);
}
