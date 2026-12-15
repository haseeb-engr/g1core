// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! HTTP and WebSocket interface. Nothing here can change the robot. The only
//! requests that change anything are pairing and logging out.

use crate::access::{Access, Client};
use crate::cameras::Cameras;
use crate::contract::{Topic, API_VERSION, JOINT_NAMES};
use crate::net::Stranger;
use crate::recorder;
use crate::store::Store;
use crate::update;
use crate::{hands, hands::Side};
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Extension, Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinSet;

pub const MAX_CLIENTS: usize = 32;
/// Places that computers on the network cannot take from the robot itself.
const LOCAL_RESERVE: usize = 8;
const COOKIE: &str = "__Host-g1core";
const MAX_DOWNLOADS: usize = 4;
const MAX_HZ: f32 = 100.0;
/// A client that accepts no data for this long is disconnected.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);
/// How often streams and downloads check that their login still holds.
const LOGIN_CHECK: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub name: String,
    pub id: String,
    pub version: &'static str,
    pub api: &'static str,
    /// "robot", "simulation" or "replay".
    pub source: &'static str,
    /// This program cannot command the robot.
    pub control: bool,
    pub joint_names: &'static [&'static str],
    pub developer: &'static str,
}

impl Info {
    pub fn new(name: String, id: String, source: &'static str) -> Self {
        Self {
            name,
            id,
            version: env!("CARGO_PKG_VERSION"),
            api: API_VERSION,
            source,
            control: false,
            joint_names: &JOINT_NAMES,
            developer: crate::DEVELOPER,
        }
    }
}

#[derive(Debug, Clone)]
pub struct App {
    pub store: Arc<Store>,
    pub info: Arc<Info>,
    pub recorder: recorder::Handle,
    pub clients: Arc<AtomicUsize>,
    pub downloads: Downloads,
    pub cameras: Cameras,
    pub update: update::Handle,
    pub hands: hands::Hub,
}

/// Places for simultaneous recording downloads.
#[derive(Debug, Clone)]
pub struct Downloads(Arc<Semaphore>);
impl Default for Downloads {
    fn default() -> Self {
        Self(Arc::new(Semaphore::new(MAX_DOWNLOADS)))
    }
}

#[derive(rust_embed::Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Web;

fn error(status: StatusCode, code: &str, text: &str) -> Response {
    (status, Json(json!({"error": code, "message": text}))).into_response()
}

/// Refuses requests that a foreign website makes through the user's browser:
/// the address must be this computer, and the page must come from us.
fn is_local(headers: &HeaderMap) -> bool {
    let text = |h| headers.get(h).and_then(|v| v.to_str().ok());
    let Some(host) = text(header::HOST) else {
        return false;
    };
    let name = host
        .rsplit_once(':')
        .filter(|(_, p)| p.bytes().all(|b| b.is_ascii_digit()))
        .map_or(host, |(n, _)| n);
    if !matches!(name, "localhost" | "127.0.0.1" | "[::1]") {
        return false;
    }
    headers.get(header::ORIGIN).is_none() || text(header::ORIGIN) == Some(&format!("http://{host}"))
}

/// Through which door a request comes.
#[derive(Debug, Clone)]
pub enum Entry {
    /// This computer only, unencrypted, no login.
    Local,
    /// The network, for everybody: unencrypted, no login, reading only. Nothing
    /// that changes or moves anything may ever be added to this door.
    Open {
        /// Pictures can show people, so the owner decides about them separately.
        camera: bool,
    },
    /// The network: encrypted, and only for paired clients.
    Network(Arc<Access>),
}

/// The login a request was made with. `None` on this computer.
#[derive(Debug, Clone)]
struct Login(Option<Session>);

/// Whether this door shows the camera.
#[derive(Debug, Clone, Copy)]
pub struct ShowCamera(pub bool);

/// What may be done through this door.
#[derive(Debug, Clone, Copy)]
struct Door {
    may_update: bool,
}

/// Marks requests that come from another computer.
#[derive(Debug, Clone, Copy)]
struct Remote(bool);

#[derive(Debug, Clone)]
struct Session {
    access: Arc<Access>,
    token: String,
    client: Client,
}

impl Login {
    /// Returns when the access has been withdrawn or has run out.
    async fn ended(&self) {
        while self.still_valid() {
            tokio::time::sleep(LOGIN_CHECK).await;
        }
    }

    fn still_valid(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|s| s.access.check(&s.token).is_some())
    }
}

/// From the header (programs) or the cookie (browsers).
fn token(headers: &HeaderMap) -> Option<String> {
    let text = |h| headers.get(h).and_then(|v| v.to_str().ok());
    if let Some(a) = text(header::AUTHORIZATION) {
        return a.strip_prefix("Bearer ").map(str::to_owned);
    }
    text(header::COOKIE)?
        .split(';')
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
        .map(str::to_owned)
}

/// A browser names the page that makes a request; it must be our own.
fn from_our_page(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    host.is_some_and(|h| origin.as_bytes() == format!("https://{h}").as_bytes())
}

async fn network_guard(access: Arc<Access>, mut req: Request, next: Next) -> Response {
    if !from_our_page(req.headers()) {
        return error(
            StatusCode::FORBIDDEN,
            "foreign_page",
            "Another website made this request",
        );
    }
    let path = req.uri().path();
    // The page itself holds no data; it has to load so that one can log in.
    let open = !path.starts_with("/v1/") || matches!(path, "/v1/pair" | "/v1/session");
    let session = token(req.headers()).and_then(|token| {
        let client = access.check(&token)?;
        Some(Session {
            access,
            token,
            client,
        })
    });
    if session.is_none() && !open {
        return error(
            StatusCode::UNAUTHORIZED,
            "login_required",
            "Pair this computer first: run g1core pair on the robot",
        );
    }
    if session.is_some() {
        if let Some(s) = req.extensions().get::<Stranger>() {
            s.logged_in();
        }
    }
    req.extensions_mut().insert(Login(session));
    req.extensions_mut().insert(Remote(true));
    secure(next.run(req).await)
}

/// For open reading. A foreign website could make its own name point to the
/// robot and then read along through a visitor's browser; it cannot do that
/// with a plain address, so only those are accepted.
fn is_plain_address(headers: &HeaderMap) -> bool {
    let text = |h| headers.get(h).and_then(|v| v.to_str().ok());
    let Some(host) = text(header::HOST) else {
        return false;
    };
    let plain =
        host.parse::<std::net::SocketAddr>().is_ok() || host.parse::<std::net::IpAddr>().is_ok();
    plain
        && (headers.get(header::ORIGIN).is_none()
            || text(header::ORIGIN) == Some(&format!("http://{host}")))
}

async fn open_guard(mut req: Request, next: Next) -> Response {
    if !is_plain_address(req.headers()) {
        return error(
            StatusCode::FORBIDDEN,
            "use_address",
            "Open this page by the robot's IP address, not by a name",
        );
    }
    req.extensions_mut().insert(Login(None));
    req.extensions_mut().insert(Remote(true));
    secure(next.run(req).await)
}

async fn guard(mut req: Request, next: Next) -> Response {
    if !is_local(req.headers()) {
        return error(
            StatusCode::FORBIDDEN,
            "not_local",
            "Open this page as http://localhost or http://127.0.0.1",
        );
    }
    req.extensions_mut().insert(Login(None));
    req.extensions_mut().insert(Remote(false));
    secure(next.run(req).await)
}

fn secure(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(
        "x-content-type-options",
        header::HeaderValue::from_static("nosniff"),
    );
    h.insert("x-frame-options", header::HeaderValue::from_static("DENY"));
    h.insert(
        "content-security-policy",
        header::HeaderValue::from_static(
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:",
        ),
    );
    h.entry(header::CACHE_CONTROL)
        .or_insert(header::HeaderValue::from_static("no-store"));
    res
}

pub fn router(app: App, entry: Entry) -> Router {
    let show = ShowCamera(!matches!(entry, Entry::Open { camera: false }));
    let door = Door {
        may_update: !matches!(entry, Entry::Open { .. }),
    };
    let common = Router::new()
        .route("/v1/info", get(info))
        .route("/v1/topics", get(topics))
        .route("/v1/topics/{name}", get(latest))
        .route(
            "/v1/flight-records",
            get(|State(a): State<App>| async move { Json(a.recorder.list()) }),
        )
        .route("/v1/flight-records/{name}", get(download))
        .route("/v1/ws", get(socket))
        .route("/v1/cameras", get(camera_list))
        .route("/v1/camera.jpg", get(picture))
        .route("/v1/camera.mjpeg", get(pictures))
        .route("/v1/update", get(update_status))
        .route(
            "/mcp",
            post(crate::mcp::handle).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .fallback(get(web))
        .layer(Extension(show))
        .layer(Extension(door));
    match entry {
        Entry::Local => common
            .merge(update_routes())
            // Only programs on the robot can know what its hands do.
            .route(
                "/v1/hands/{side}",
                post(hand_report).layer(DefaultBodyLimit::max(8 * 1024)),
            )
            .route("/v1/session", get(|| async { session_info(false, None) }))
            .layer(middleware::from_fn(guard))
            .with_state(app),
        Entry::Open { .. } => common
            .route("/v1/session", get(|| async { session_info(false, None) }))
            .layer(middleware::from_fn(open_guard))
            .with_state(app),
        Entry::Network(access) => {
            let a = access.clone();
            common
                .merge(update_routes())
                .route(
                    "/v1/session",
                    get(|Extension(l): Extension<Login>| async move {
                        session_info(true, l.0.as_ref())
                    }),
                )
                .route("/v1/pair", post(move |s, b| pair(a, s, b)))
                .route("/v1/logout", post(logout))
                .layer(DefaultBodyLimit::max(4096))
                .layer(middleware::from_fn(move |r, n| {
                    network_guard(access.clone(), r, n)
                }))
                .with_state(app)
        }
    }
}

async fn hand_report(
    State(app): State<App>,
    Path(side): Path<String>,
    Json(report): Json<hands::Report>,
) -> Response {
    let Some(side) = Side::from_name(&side) else {
        return error(StatusCode::NOT_FOUND, "no_such_hand", "Use left or right");
    };
    match app.hands.report(side, report) {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, "bad_report", &e),
    }
}

/// Only for doors behind which somebody may change something.
fn update_routes() -> Router<App> {
    Router::new()
        .route("/v1/update", post(update_start))
        .route("/v1/update/file", post(update_file))
}

async fn update_status(State(app): State<App>, Extension(d): Extension<Door>) -> Response {
    Json(app.update.status(d.may_update).await).into_response()
}

fn update_answer(r: anyhow::Result<()>, login: &Login) -> Response {
    let who = login.0.as_ref().map_or("this robot", |s| &s.client.name);
    match r {
        Ok(()) => {
            tracing::info!("update started by {who}");
            Json(json!({"started": true})).into_response()
        }
        Err(e) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "update_failed",
            &format!("{e:#}"),
        ),
    }
}

async fn update_start(State(app): State<App>, Extension(login): Extension<Login>) -> Response {
    update_answer(app.update.start().await, &login)
}

async fn update_file(
    State(app): State<App>,
    Extension(login): Extension<Login>,
    body: Body,
) -> Response {
    update_answer(app.update.upload(body).await, &login)
}

fn session_info(login_required: bool, s: Option<&Session>) -> Response {
    Json(json!({
        "login_required": login_required,
        "logged_in": !login_required || s.is_some(),
        "client": s.map(|s| json!({"id": s.client.id, "name": s.client.name, "role": s.client.role, "expires_s": s.client.expires_s})),
    }))
    .into_response()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairRequest {
    code: String,
    /// Browsers keep the token in a cookie that no script can read.
    #[serde(default)]
    browser: bool,
}

/// File work for logins, one at a time and off the threads that serve data.
async fn on_files<T: Send + 'static>(
    access: Arc<Access>,
    work: impl FnOnce(&Access) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    static ONE: Semaphore = Semaphore::const_new(1);
    let _turn = ONE.acquire().await?;
    tokio::task::spawn_blocking(move || work(&access)).await?
}

async fn pair(access: Arc<Access>, State(app): State<App>, Json(r): Json<PairRequest>) -> Response {
    let code = r.code;
    let (client, token) = match on_files(access, move |a| a.redeem(&code)).await {
        Ok(Some(x)) => x,
        Ok(None) => {
            return error(
                StatusCode::FORBIDDEN,
                "wrong_code",
                "This code is wrong, already used or older than 10 minutes",
            )
        }
        Err(e) => {
            tracing::error!("pairing failed: {e:#}");
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "pairing_failed",
                "The robot could not store the login",
            );
        }
    };
    tracing::info!("paired {:?} ({})", client.name, client.id);
    let mut body = json!({"robot": app.info.name, "robot_id": app.info.id, "client_id": client.id, "expires_s": client.expires_s});
    if !r.browser {
        body["token"] = token.into();
        return Json(body).into_response();
    }
    let seconds = client.expires_s.saturating_sub(client.created_s);
    let cookie =
        format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={seconds}");
    ([(header::SET_COOKIE, cookie)], Json(body)).into_response()
}

/// Gives up one's own access.
async fn logout(Extension(login): Extension<Login>) -> Response {
    if let Some(s) = login.0 {
        let id = s.client.id.clone();
        if let Err(e) = on_files(s.access, move |a| a.revoke(&id)).await {
            tracing::error!("logout failed: {e:#}");
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "logout_failed",
                "The robot could not remove the login",
            );
        }
        tracing::info!("{:?} ({}) logged out", s.client.name, s.client.id);
    }
    let cookie = format!("{COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0");
    ([(header::SET_COOKIE, cookie)], Json(json!({}))).into_response()
}

/// "yes", "no" (there is none) or "not_shared" (the owner has not allowed it here).
fn camera_state(app: &App, show: ShowCamera) -> &'static str {
    match (app.cameras.exist(), show.0) {
        (false, _) => "no",
        (true, false) => "not_shared",
        (true, true) => "yes",
    }
}

fn camera_refused(app: &App, show: ShowCamera) -> Option<Response> {
    match camera_state(app, show) {
        "no" => Some(error(
            StatusCode::NOT_FOUND,
            "no_camera",
            "There is no camera",
        )),
        "not_shared" => Some(error(
            StatusCode::FORBIDDEN,
            "camera_not_shared",
            "The owner of the robot has not shared the camera on this network",
        )),
        _ => None,
    }
}

fn camera_failed(why: &str) -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "no_picture", why)
}

async fn camera_list(State(app): State<App>, Extension(show): Extension<ShowCamera>) -> Response {
    if let Some(r) = camera_refused(&app, show) {
        return r;
    }
    Json(app.cameras.list()).into_response()
}

fn unknown_camera() -> Response {
    error(
        StatusCode::NOT_FOUND,
        "no_camera",
        "There is no camera with this id; /v1/cameras lists them",
    )
}

#[derive(Debug, Deserialize)]
struct Which {
    camera: Option<String>,
}

async fn picture(
    State(app): State<App>,
    Extension(show): Extension<ShowCamera>,
    Query(which): Query<Which>,
) -> Response {
    if let Some(r) = camera_refused(&app, show) {
        return r;
    }
    let Some(camera) = app.cameras.get(which.camera.as_deref()) else {
        return unknown_camera();
    };
    match camera.next(0).await {
        Ok(p) => (
            [
                ("content-type", "image/jpeg".to_owned()),
                ("x-seq", p.seq.to_string()),
                ("x-time-ns", p.t_ns.to_string()),
                ("x-age-ms", p.at.elapsed().as_millis().to_string()),
                ("x-sent-ms", app.store.now_ms().to_string()),
            ],
            p.jpeg.clone(),
        )
            .into_response(),
        Err(e) => camera_failed(&e),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamWish {
    fps: Option<f32>,
    camera: Option<String>,
}

/// A stream that browsers show as a moving picture. A slow client gets fewer
/// pictures, never older ones.
async fn pictures(
    State(app): State<App>,
    Extension(show): Extension<ShowCamera>,
    Extension(login): Extension<Login>,
    Query(wish): Query<StreamWish>,
) -> Response {
    if let Some(r) = camera_refused(&app, show) {
        return r;
    }
    let fps = wish.fps.unwrap_or(5.0);
    if !(0.1..=15.0).contains(&fps) {
        return error(
            StatusCode::BAD_REQUEST,
            "bad_fps",
            "fps must be between 0.1 and 15",
        );
    }
    let Some(camera) = app.cameras.get(wish.camera.as_deref()) else {
        return unknown_camera();
    };
    let Some(place) = app.cameras.stream_place() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "too_many_viewers",
            "Too many people are watching the camera; try again later",
        );
    };
    let first = match camera.next(0).await {
        Ok(p) => p,
        Err(e) => return camera_failed(&e),
    };
    let (tx, mut rx) = mpsc::channel::<Bytes>(1);
    let store = app.store.clone();
    tokio::spawn(async move {
        let _place = place;
        let send = async {
            let period = Duration::from_secs_f32(1.0 / fps);
            let mut p = first;
            let mut due = tokio::time::Instant::now();
            let mut begin = "--picture\r\n";
            loop {
                due = (due + period).max(tokio::time::Instant::now());
                let mut part = format!(
                    "{begin}Content-Type: image/jpeg\r\nContent-Length: {}\r\nX-Seq: {}\r\nX-Time-Ns: {}\r\nX-Age-Ms: {}\r\nX-Sent-Ms: {}\r\n\r\n",
                    p.jpeg.len(), p.seq, p.t_ns, p.at.elapsed().as_millis(), store.now_ms()
                )
                .into_bytes();
                part.extend_from_slice(&p.jpeg);
                // Browsers show a picture only once they have seen the next border.
                part.extend_from_slice(b"\r\n--picture\r\n");
                begin = "";
                match tokio::time::timeout(SEND_TIMEOUT, tx.send(part.into())).await {
                    Ok(Ok(())) => {}
                    _ => return,
                }
                // Until the client has taken it; otherwise the next one would wait and age.
                match tokio::time::timeout(SEND_TIMEOUT, tx.reserve()).await {
                    Ok(Ok(_)) => {}
                    _ => return,
                }
                // A little early, so that a picture due now is not missed.
                tokio::time::sleep_until(due - period / 10).await;
                match camera.next(p.seq).await {
                    Ok(n) => p = n,
                    Err(e) => return tracing::warn!("camera stream ended: {e}"),
                }
            }
        };
        tokio::select! {
            () = send => {}
            () = login.ended() => {}
        }
    });
    let stream = futures_util::stream::poll_fn(move |cx| {
        rx.poll_recv(cx)
            .map(|c| c.map(Ok::<_, std::convert::Infallible>))
    });
    (
        [(
            header::CONTENT_TYPE,
            "multipart/x-mixed-replace; boundary=picture",
        )],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn info(State(app): State<App>, Extension(show): Extension<ShowCamera>) -> Response {
    #[derive(Serialize)]
    struct Now<'a> {
        #[serde(flatten)]
        info: &'a Info,
        /// Same clock as `sent_ms` in messages.
        now_ms: u64,
        camera: &'static str,
    }
    Json(Now {
        info: &app.info,
        now_ms: app.store.now_ms(),
        camera: camera_state(&app, show),
    })
    .into_response()
}

async fn topics() -> Response {
    let list: Vec<_> = Topic::ALL
        .iter()
        .map(|t| {
            json!({
                "name": t.name(), "description": t.description(),
                "stale_after_ms": t.stale_after_ms(), "schema": t.schema(),
            })
        })
        .collect();
    Json(list).into_response()
}

async fn latest(State(app): State<App>, Path(name): Path<String>) -> Response {
    let Some(topic) = Topic::from_name(&name) else {
        return error(
            StatusCode::NOT_FOUND,
            "unknown_topic",
            "See /v1/topics for the list",
        );
    };
    let body = app.store.envelope(topic);
    ([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

async fn download(
    State(app): State<App>,
    Extension(login): Extension<Login>,
    Path(name): Path<String>,
) -> Response {
    let missing = || {
        error(
            StatusCode::NOT_FOUND,
            "unknown_recording",
            "See /v1/flight-records for the list",
        )
    };
    let Some(path) = app.recorder.path(&name) else {
        return missing();
    };
    let Ok(place) = app.downloads.0.clone().try_acquire_owned() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "too_many_downloads",
            "Try again when another download has finished",
        );
    };
    let Ok(mut file) = tokio::fs::File::open(path).await else {
        return missing();
    };
    let (tx, mut rx) = mpsc::channel::<Bytes>(2);
    let complete = Arc::new(AtomicBool::new(false));
    let done = complete.clone();
    tokio::spawn(async move {
        let _place = place;
        let send = async {
            loop {
                let mut buf = Vec::with_capacity(64 * 1024);
                match file.read_buf(&mut buf).await {
                    Ok(0) => return done.store(true, Ordering::Release),
                    Ok(_) => {}
                    Err(e) => return tracing::warn!("reading a recording: {e}"),
                }
                // A client that stalls gives up its place.
                match tokio::time::timeout(DOWNLOAD_TIMEOUT, tx.send(Bytes::from(buf))).await {
                    Ok(Ok(())) => {}
                    _ => return,
                }
            }
        };
        tokio::select! {
            () = send => {}
            () = login.ended() => {}
        }
    });
    // Breaks the connection off when data is missing, so that a part of a file
    // never looks like the whole.
    let mut broken = false;
    let stream = futures_util::stream::poll_fn(move |cx| {
        if broken {
            return Poll::Ready(None);
        }
        rx.poll_recv(cx).map(|chunk| match chunk {
            Some(c) => Some(Ok(c)),
            None if complete.load(Ordering::Acquire) => None,
            None => {
                broken = true;
                Some(Err(std::io::Error::other("the download was stopped")))
            }
        })
    });
    let disposition = format!("attachment; filename=\"{name}\"");
    (
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn web(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("v1/") {
        return error(
            StatusCode::NOT_FOUND,
            "unknown_route",
            "See the API documentation",
        );
    }
    let path = if path.is_empty() { "index.html" } else { path };
    match Web::get(path) {
        Some(f) => {
            let cache = if path.starts_with("assets/") {
                "max-age=31536000, immutable"
            } else {
                "no-store"
            };
            let mime = f.metadata.mimetype().to_owned();
            (
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, cache.to_owned()),
                ],
                f.data,
            )
                .into_response()
        }
        None => error(StatusCode::NOT_FOUND, "not_found", "No such page"),
    }
}

/// What a client may send.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscribe {
    /// Topic name to highest wanted rate in messages per second. Replaces the
    /// previous choice completely.
    subscribe: BTreeMap<String, f32>,
}

fn parse(text: &str) -> Result<Vec<(Topic, Duration)>, String> {
    let s: Subscribe = serde_json::from_str(text).map_err(|e| format!("not understood: {e}"))?;
    s.subscribe
        .into_iter()
        .map(|(name, hz)| {
            let topic = Topic::from_name(&name).ok_or_else(|| format!("unknown topic {name:?}"))?;
            if !(hz > 0.0 && hz <= MAX_HZ) {
                return Err(format!(
                    "rate for {name} must be above 0 and at most {MAX_HZ}"
                ));
            }
            Ok((topic, Duration::from_secs_f32((1.0 / hz).min(3600.0))))
        })
        .collect()
}

async fn socket(
    State(app): State<App>,
    Extension(login): Extension<Login>,
    Extension(remote): Extension<Remote>,
    ws: WebSocketUpgrade,
) -> Response {
    let places = if remote.0 {
        MAX_CLIENTS - LOCAL_RESERVE
    } else {
        MAX_CLIENTS
    };
    let slot = ClientSlot(app.clients.clone());
    if slot.0.fetch_add(1, Ordering::Relaxed) >= places {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "too_many_clients",
            "Close another connection first",
        );
    }
    ws.max_message_size(8 * 1024)
        .on_upgrade(move |s| async move {
            let _slot = slot;
            tokio::select! {
                () = serve(app.store, s) => {}
                () = login.ended() => {}
            }
        })
}

struct ClientSlot(Arc<AtomicUsize>);
impl Drop for ClientSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Sends the newest value of one topic, on average once per `period`. While the
/// client is busy nothing queues up: values in between are skipped.
async fn forward(store: Arc<Store>, topic: Topic, period: Duration, out: mpsc::Sender<String>) {
    let mut rx = store.watch(topic);
    rx.mark_changed();
    let mut next = Instant::now();
    loop {
        if rx.changed().await.is_err() {
            return;
        }
        let Ok(permit) = out.reserve().await else {
            return;
        };
        // Created only now that there is room, so it holds the newest value.
        rx.mark_unchanged();
        if store.latest(topic).is_none() {
            // Nothing yet. The place in the queue must not be kept meanwhile.
            continue;
        }
        permit.send(store.envelope(topic));
        // Keeps the average exact although samples arrive with jitter, and does
        // not catch up with a burst after a pause.
        next = (next + period).max(Instant::now());
        next = next.min(Instant::now() + period);
        tokio::time::sleep_until(next.into()).await;
    }
}

async fn serve(store: Arc<Store>, mut ws: WebSocket) {
    let (tx, mut rx) = mpsc::channel::<String>(1);
    let mut tasks = JoinSet::new();
    let mut ping = tokio::time::interval(Duration::from_secs(5));
    let mut heard = Instant::now();
    loop {
        let out = tokio::select! {
            Some(text) = rx.recv() => Message::text(text),
            _ = ping.tick() => {
                if heard.elapsed() > Duration::from_secs(35) {
                    return;
                }
                Message::Ping(Bytes::new())
            }
            msg = ws.recv() => {
                heard = Instant::now();
                match msg {
                    Some(Ok(Message::Text(t))) => match parse(&t) {
                        Ok(list) => {
                            tasks.shutdown().await;
                            for (topic, period) in list {
                                tasks.spawn(forward(store.clone(), topic, period, tx.clone()));
                            }
                            continue;
                        }
                        Err(e) => Message::text(json!({"error": "bad_request", "message": e}).to_string()),
                    },
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => continue,
                }
            }
        };
        match tokio::time::timeout(SEND_TIMEOUT, ws.send(out)).await {
            Ok(Ok(())) => {}
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(host: &str, origin: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, host.parse().unwrap());
        if let Some(o) = origin {
            h.insert(header::ORIGIN, o.parse().unwrap());
        }
        h
    }

    #[test]
    fn only_this_computer_and_our_own_page() {
        assert!(is_local(&headers("localhost:8700", None)));
        assert!(is_local(&headers("127.0.0.1", None)));
        assert!(is_local(&headers("[::1]:8700", None)));
        assert!(is_local(&headers(
            "localhost:8700",
            Some("http://localhost:8700")
        )));
        assert!(!is_local(&headers("evil.example:8700", None)));
        assert!(!is_local(&headers("localhost.evil.example", None)));
        assert!(!is_local(&headers(
            "localhost:8700",
            Some("http://evil.example")
        )));
        assert!(!is_local(&headers("localhost:8700", Some("null"))));
        assert!(!is_local(&HeaderMap::new()));
    }

    #[test]
    fn open_reading_needs_a_plain_address() {
        assert!(is_plain_address(&headers("172.16.0.5:8701", None)));
        assert!(is_plain_address(&headers(
            "172.16.0.5:8701",
            Some("http://172.16.0.5:8701")
        )));
        assert!(!is_plain_address(&headers("evil.example:8701", None)));
        assert!(!is_plain_address(&headers(
            "172.16.0.5:8701",
            Some("http://evil.example")
        )));
        assert!(!is_plain_address(&HeaderMap::new()));
    }

    #[test]
    fn finds_the_token() {
        let h = |k: header::HeaderName, v: &str| HeaderMap::from_iter([(k, v.parse().unwrap())]);
        assert_eq!(
            token(&h(header::AUTHORIZATION, "Bearer abc")).as_deref(),
            Some("abc")
        );
        assert_eq!(token(&h(header::AUTHORIZATION, "Basic abc")), None);
        assert_eq!(
            token(&h(header::COOKIE, "a=1; __Host-g1core=xyz; b=2")).as_deref(),
            Some("xyz")
        );
        assert_eq!(
            token(&h(header::COOKIE, "x__Host-g1core=xyz; __Host-g1core2=no")),
            None
        );
        assert_eq!(token(&HeaderMap::new()), None);
    }

    #[test]
    fn network_requests_must_come_from_our_page() {
        assert!(from_our_page(&headers("10.0.0.5:8743", None)));
        assert!(from_our_page(&headers(
            "10.0.0.5:8743",
            Some("https://10.0.0.5:8743")
        )));
        assert!(!from_our_page(&headers(
            "10.0.0.5:8743",
            Some("http://10.0.0.5:8743")
        )));
        assert!(!from_our_page(&headers(
            "10.0.0.5:8743",
            Some("https://10.0.0.5:9000")
        )));
        assert!(!from_our_page(&headers("10.0.0.5:8743", Some("null"))));
    }

    #[test]
    fn subscriptions_are_checked() {
        assert_eq!(
            parse(r#"{"subscribe":{"joints":20,"battery":1}}"#)
                .unwrap()
                .len(),
            2
        );
        for bad in [
            "",
            "[]",
            r#"{"subscribe":{"nope":1}}"#,
            r#"{"subscribe":{"joints":0}}"#,
            r#"{"subscribe":{"joints":-1}}"#,
            r#"{"subscribe":{"joints":1e9}}"#,
            r#"{"walk":1}"#,
            r#"{"subscribe":{},"walk":1}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
