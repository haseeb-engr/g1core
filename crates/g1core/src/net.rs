// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Access from other computers: open reading, or encrypted for paired ones.
//!
//! Listens on exactly one network interface, never on the robot's internal
//! one. If anything here fails, monitoring goes on and a warning is shown.

use crate::access::{sha256, write_private, Access};
use crate::api;
use crate::config::Read;
use anyhow::{bail, ensure, Context, Result};
use axum::Router;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use tokio_rustls::{rustls, TlsAcceptor};

/// Connections that have not logged in. Logged-in ones do not count, so
/// strangers cannot push them out.
const MAX_STRANGERS: usize = 64;
const MAX_PER_ADDRESS: usize = 24;
/// A connection without login ends after this time, whatever it does.
const STRANGER_TIME: Duration = Duration::from_secs(30);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY: Duration = Duration::from_secs(10);

/// Why network access is not working, for the health display.
pub type Note = Arc<Mutex<Option<String>>>;

/// Tells `g1core pair` where the running agent can be reached.
#[derive(Debug, Serialize, Deserialize)]
pub struct Place {
    pub interface: String,
    pub port: u16,
    /// SHA-256 of the certificate; clients use it to recognise this robot.
    /// Absent while reading is open to everybody.
    pub fingerprint: Option<String>,
}

impl Place {
    pub fn load(dir: &Path) -> Result<Self> {
        let b = std::fs::read(dir.join("network.json"))
            .context("network access is off; start g1core with --network INTERFACE")?;
        serde_json::from_slice(&b).context("network.json is damaged")
    }

    pub fn addresses(&self) -> Vec<Ipv4Addr> {
        let all = if_addrs::get_if_addrs().unwrap_or_default();
        all.into_iter()
            .filter(|i| i.name == self.interface)
            .filter_map(|i| match i.ip() {
                IpAddr::V4(a) => Some(a),
                IpAddr::V6(_) => None,
            })
            .collect()
    }
}

/// The robot's certificate, created once. It is the robot's identity, so a
/// damaged one is an error and never silently replaced.
fn identity(
    dir: &Path,
    name: &str,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let (cert, key) = (dir.join("tls.crt"), dir.join("tls.key"));
    if !cert.exists() && !key.exists() {
        std::fs::create_dir_all(dir)?;
        let plain: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let mut p = rcgen::CertificateParams::new(vec!["g1core".into(), format!("{plain}.local")])?;
        p.distinguished_name = rcgen::DistinguishedName::new();
        p.distinguished_name
            .push(rcgen::DnType::CommonName, format!("g1core {name}"));
        let pair = rcgen::KeyPair::generate()?;
        let made = p.self_signed(&pair)?;
        write_private(&key, pair.serialize_pem().as_bytes())?;
        write_private(&cert, made.pem().as_bytes())?;
    }
    let hint = "delete both tls.crt and tls.key to give this robot a new identity; everybody must then pair again";
    let chain = CertificateDer::pem_file_iter(&cert)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| anyhow::anyhow!("{}: {e} ({hint})", cert.display()))?;
    ensure!(!chain.is_empty(), "{} is empty ({hint})", cert.display());
    let key = PrivateKeyDer::from_pem_file(&key)
        .map_err(|e| anyhow::anyhow!("{}: {e} ({hint})", key.display()))?;
    Ok((chain, key))
}

fn tls(dir: &Path, name: &str) -> Result<(TlsAcceptor, String)> {
    let (chain, key) = identity(dir, name)?;
    let fingerprint = sha256(&chain[0]);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .context("the certificate and its key do not fit together")?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((TlsAcceptor::from(Arc::new(cfg)), fingerprint))
}

/// Bound to the interface itself, not to an address: it keeps working when the
/// address changes, and nothing arriving elsewhere is ever answered.
fn bind(interface: &str, port: u16) -> Result<TcpListener> {
    let s = TcpSocket::new_v4()?;
    s.set_reuseaddr(true)?;
    s.bind_device(Some(interface.as_bytes()))
        .with_context(|| format!("network interface {interface}"))?;
    s.bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
        .with_context(|| format!("port {port}"))?;
    Ok(s.listen(64)?)
}

/// Counts connections without login, in total and per address.
#[derive(Debug, Clone, Default)]
struct Places(Arc<Mutex<HashMap<IpAddr, usize>>>);
#[derive(Debug)]
struct Seat(Places, IpAddr);

/// Attached to every request of a connection. Logging in frees its seat.
#[derive(Debug, Clone)]
pub struct Stranger(Arc<Mutex<Option<Seat>>>);

impl Stranger {
    pub fn logged_in(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
    fn is_still(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl Places {
    fn take(&self, ip: IpAddr) -> Option<Seat> {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if m.values().sum::<usize>() >= MAX_STRANGERS
            || m.get(&ip).is_some_and(|n| *n >= MAX_PER_ADDRESS)
        {
            return None;
        }
        *m.entry(ip).or_default() += 1;
        Some(Seat(self.clone(), ip))
    }
}
impl Drop for Seat {
    fn drop(&mut self) {
        let mut m = self.0 .0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = m.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

fn http() -> hyper::server::conn::http1::Builder {
    let mut b = hyper::server::conn::http1::Builder::new();
    b.timer(TokioTimer::new())
        .header_read_timeout(REQUEST_TIMEOUT);
    b
}

async fn connection(tls: Option<TlsAcceptor>, app: Router, tcp: TcpStream, seat: Seat) {
    let Some(tls) = tls else {
        // Open reading. The seat is held until the request or page is done.
        let _seat = seat;
        let _ = http()
            .serve_connection(TokioIo::new(tcp), TowerToHyperService::new(app))
            .with_upgrades()
            .await;
        return;
    };
    let began = tokio::time::Instant::now();
    let stranger = Stranger(Arc::new(Mutex::new(Some(seat))));
    let _ = tcp.set_nodelay(true);
    let Ok(Ok(stream)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, tls.accept(tcp)).await else {
        return;
    };
    let app = app.layer(axum::Extension(stranger.clone()));
    let serve = http()
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
        .with_upgrades();
    tokio::pin!(serve);
    // Errors here are clients going away; there is nobody left to tell.
    tokio::select! {
        _ = &mut serve => {}
        () = tokio::time::sleep_until(began + STRANGER_TIME) => {
            if !stranger.is_still() {
                let _ = serve.await;
            }
        }
    }
}

/// Every G1 uses this range inside, whatever the interface is called.
fn is_internal(a: &Ipv4Addr) -> bool {
    a.octets()[..3] == [192, 168, 123]
}

/// Checked for each connection, because an interface can change its address.
fn is_allowed(tcp: &TcpStream) -> bool {
    let inside = |a: std::io::Result<SocketAddr>| match a.map(|a| a.ip()) {
        Ok(IpAddr::V4(a)) => is_internal(&a),
        _ => true,
    };
    !inside(tcp.local_addr()) && !inside(tcp.peer_addr())
}

async fn accept(listener: TcpListener, tls: Option<TlsAcceptor>, app: Router) -> std::io::Error {
    let places = Places::default();
    let mut failures = 0;
    loop {
        match listener.accept().await {
            Ok((tcp, from)) => {
                failures = 0;
                if !is_allowed(&tcp) {
                    continue;
                }
                let Some(seat) = places.take(from.ip()) else {
                    continue;
                };
                let (tls, app) = (tls.clone(), app.clone());
                tokio::spawn(connection(tls, app, tcp, seat));
            }
            // For example out of file handles: wait instead of spinning.
            Err(e) => {
                failures += 1;
                if failures > 20 {
                    return e;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// Refuses settings that would expose the robot's own network.
pub fn check(interface: &str, robot: Option<&str>) -> Result<()> {
    ensure!(
        !interface.is_empty() && interface.len() < 16 && !interface.contains('/'),
        "{interface:?} is not a network interface"
    );
    if robot == Some(interface) {
        bail!("{interface} is the robot's internal network and must never be opened; use the WiFi, e.g. wlan0");
    }
    let place = Place {
        interface: interface.into(),
        port: 0,
        fingerprint: None,
    };
    if place.addresses().iter().any(is_internal) {
        bail!("{interface} is connected to 192.168.123.x, the robot's internal network, and must never be opened");
    }
    Ok(())
}

/// Where to listen, and for whom.
#[derive(Debug, Clone)]
pub struct Door {
    pub interface: String,
    pub port: u16,
    pub read: Read,
    /// Whether open reading includes the camera.
    pub camera: bool,
    /// Whether `g1core pair` describes this door. One door does.
    pub main: bool,
}

/// Serves until the process ends, trying again whenever the network fails.
pub async fn run(
    app: api::App,
    access: Arc<Access>,
    dir: std::path::PathBuf,
    door: Door,
    robot: Option<String>,
    note: Note,
) {
    let Door {
        interface,
        port,
        read,
        camera,
        main,
    } = door;
    let set = |v: Option<String>| {
        let mut n = note.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(text) = v.as_ref().filter(|v| n.as_ref() != Some(v)) {
            tracing::warn!("no network access: {text}");
        }
        *n = v;
    };
    let name = app.info.name.clone();
    let router = match read {
        Read::Open => api::router(app, api::Entry::Open { camera }),
        Read::Paired => api::router(app, api::Entry::Network(access)),
    };
    let (scheme, who) = match read {
        Read::Open => ("http", "everybody"),
        Read::Paired => ("https", "paired computers"),
    };
    loop {
        let ready = check(&interface, robot.as_deref()).and_then(|()| {
            let (tls, fingerprint) = match read {
                Read::Open => (None, None),
                Read::Paired => tls(&dir, &name).map(|(t, f)| (Some(t), Some(f)))?,
            };
            let listener = bind(&interface, port)?;
            let place = Place {
                interface: interface.clone(),
                port,
                fingerprint,
            };
            if main {
                write_private(&dir.join("network.json"), &serde_json::to_vec(&place)?)?;
            }
            Ok((listener, tls, place))
        });
        match ready {
            Ok((listener, tls, place)) => {
                set(None);
                let at: Vec<_> = place
                    .addresses()
                    .iter()
                    .map(|a| format!("{scheme}://{a}:{port}"))
                    .collect();
                tracing::info!("open to {who} on {interface}: {}", at.join(", "));
                let e = accept(listener, tls, router.clone()).await;
                set(Some(e.to_string()));
            }
            Err(e) => set(Some(format!("{e:#}"))),
        }
        tokio::time::sleep(RETRY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_robots_network_is_never_opened() {
        assert!(check("eth0", Some("eth0")).is_err());
        assert!(check("wlan0", Some("eth0")).is_ok());
        assert!(check("", None).is_err() && check("../x", None).is_err());
    }

    #[test]
    fn identity_is_kept_and_never_replaced_silently() {
        let d = tempfile::tempdir().unwrap();
        let a = tls(d.path(), "Robo 1").unwrap().1;
        assert_eq!(a, tls(d.path(), "other").unwrap().1);
        std::fs::remove_file(d.path().join("tls.key")).unwrap();
        assert!(tls(d.path(), "Robo 1").is_err());
        std::fs::write(d.path().join("tls.key"), "junk").unwrap();
        assert!(tls(d.path(), "Robo 1").is_err());
    }

    #[test]
    fn knows_the_internal_range() {
        assert!(is_internal(&Ipv4Addr::new(192, 168, 123, 164)));
        assert!(!is_internal(&Ipv4Addr::new(192, 168, 124, 1)));
        assert!(!is_internal(&Ipv4Addr::new(172, 16, 123, 1)));
    }

    #[test]
    fn connections_per_address_are_limited() {
        let p = Places::default();
        let ip = IpAddr::from([10, 0, 0, 1]);
        let seats: Vec<_> = (0..MAX_PER_ADDRESS).map(|_| p.take(ip).unwrap()).collect();
        assert!(p.take(ip).is_none());
        assert!(p.take(IpAddr::from([10, 0, 0, 2])).is_some());
        drop(seats);
        assert!(p.take(ip).is_some());
        assert_eq!(p.0.lock().unwrap().len(), 0);
    }
}
