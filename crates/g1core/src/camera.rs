// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Pictures of one camera.
//!
//! Pictures are fetched only while somebody is watching, are never stored, and
//! one that has stopped changing is never passed on as current.

use anyhow::{Context, Result};
use axum::body::Bytes;
use rustix::process::{kill_process, Pid, Signal};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;

/// Keeps the camera open this long after the last wish for a picture.
const LINGER: Duration = Duration::from_secs(5);
/// The G1 makes 15 pictures a second; asking a little more often misses none.
const PERIOD: Duration = Duration::from_millis(50);
/// Two real pictures are never identical, so this long means a frozen camera.
const FROZEN: Duration = Duration::from_secs(2);
const CURRENT: Duration = Duration::from_millis(300);
/// Long enough for a camera that has to be started first.
const WAIT: Duration = Duration::from_secs(8);

#[derive(Debug)]
pub struct Picture {
    pub seq: u64,
    /// Wall clock when the picture was asked for. The exposure was up to about
    /// 0.1 s earlier; the robot does not report it.
    pub t_ns: u64,
    pub at: Instant,
    pub jpeg: Bytes,
}

/// Where pictures come from.
pub trait Source: Send + 'static {
    /// The newest JPEG picture; may block for a moment.
    fn fetch(&mut self) -> Result<Vec<u8>>;
    /// Nobody is watching any more: let go of the camera.
    fn rest(&mut self) {}
}

impl<F: FnMut() -> Result<Vec<u8>> + Send + 'static> Source for F {
    fn fetch(&mut self) -> Result<Vec<u8>> {
        self()
    }
}

/// A program that is started when it is needed.
#[derive(Debug, Default)]
pub struct Helper {
    child: Option<Child>,
    tried: Option<Instant>,
}

impl Helper {
    /// Starts `command` unless it is running, at most every two seconds.
    pub fn keep_running(&mut self, command: impl FnOnce() -> Result<Command>) -> Result<()> {
        if let Some(c) = &mut self.child {
            if c.try_wait()?.is_none() {
                return Ok(());
            }
            self.child = None;
        }
        let pause = Duration::from_secs(2);
        anyhow::ensure!(
            self.tried.is_none_or(|t| t.elapsed() > pause),
            "the camera could not be opened; another program may be using it"
        );
        let mut command = command()?;
        self.tried = Some(Instant::now());
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("starting {}", command.get_program().display()))?;
        self.child = Some(child);
        Ok(())
    }

    pub fn stop(&mut self) {
        let Some(mut c) = self.child.take() else {
            return;
        };
        if let Some(pid) = Pid::from_raw(c.id().cast_signed()) {
            let _ = kill_process(pid, Signal::TERM);
        }
        for _ in 0..30 {
            if !matches!(c.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = c.kill();
        let _ = c.wait();
    }
}

#[derive(Debug)]
struct Inner {
    wanted: Mutex<Option<Instant>>,
    wake: Condvar,
    latest: watch::Sender<Option<Arc<Picture>>>,
    problem: Mutex<Option<String>>,
}

/// The default has no camera.
#[derive(Debug, Clone, Default)]
pub struct Handle(Option<Arc<Inner>>);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    /// Whether it had to wait.
    fn wait_until_wanted(&self, source: &mut impl Source) -> bool {
        let idle = |w: &Option<Instant>| w.is_none_or(|t| t.elapsed() > LINGER);
        if !idle(&lock(&self.wanted)) {
            return false;
        }
        source.rest();
        let mut w = lock(&self.wanted);
        while idle(&w) {
            w = self.wake.wait(w).unwrap_or_else(PoisonError::into_inner);
        }
        true
    }

    fn run(&self, mut source: impl Source) {
        let mut last = Vec::new();
        let mut changed = Instant::now();
        let mut seq = 0;
        loop {
            if self.wait_until_wanted(&mut source) {
                changed = Instant::now();
            }
            let at = Instant::now();
            let t_ns = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64);
            match source.fetch() {
                Ok(b) if !b.starts_with(&[0xFF, 0xD8]) => {
                    *lock(&self.problem) =
                        Some("the camera sent something else than a JPEG".into());
                }
                Ok(b) if b == last => {
                    if changed.elapsed() > FROZEN {
                        *lock(&self.problem) = Some("the camera picture is frozen".into());
                    }
                }
                Ok(b) => {
                    last.clone_from(&b);
                    changed = at;
                    seq += 1;
                    *lock(&self.problem) = None;
                    self.latest.send_replace(Some(Arc::new(Picture {
                        seq,
                        t_ns,
                        at,
                        jpeg: b.into(),
                    })));
                }
                Err(e) => {
                    *lock(&self.problem) = Some(format!("{e:#}"));
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            std::thread::sleep(PERIOD.saturating_sub(at.elapsed()));
        }
    }
}

impl Handle {
    pub fn start(source: impl Source) -> Result<Self> {
        let inner = Arc::new(Inner {
            wanted: Mutex::default(),
            wake: Condvar::new(),
            latest: watch::Sender::new(None),
            problem: Mutex::default(),
        });
        let i = inner.clone();
        std::thread::Builder::new()
            .name("camera".into())
            .spawn(move || i.run(source))?;
        Ok(Self(Some(inner)))
    }

    pub fn exists(&self) -> bool {
        self.0.is_some()
    }

    /// A current picture that is newer than number `after`.
    pub async fn next(&self, after: u64) -> Result<Arc<Picture>, String> {
        let Some(i) = &self.0 else {
            return Err("there is no camera".into());
        };
        let mut rx = i.latest.subscribe();
        *lock(&i.wanted) = Some(Instant::now());
        i.wake.notify_one();
        let new = rx.wait_for(|p| {
            p.as_ref()
                .is_some_and(|p| p.seq > after && p.at.elapsed() < CURRENT)
        });
        let got = match tokio::time::timeout(WAIT, new).await {
            Ok(Ok(p)) => p.clone(),
            _ => None,
        };
        got.ok_or_else(|| {
            lock(&i.problem)
                .clone()
                .unwrap_or_else(|| "the camera does not answer".into())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[tokio::test]
    async fn fetches_only_while_wanted() {
        let n = Arc::new(AtomicU32::new(0));
        let c = n.clone();
        let h = Handle::start(move || {
            let i = c.fetch_add(1, Ordering::Relaxed);
            Ok([&[0xFF, 0xD8][..], &i.to_le_bytes()].concat())
        })
        .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(n.load(Ordering::Relaxed), 0);
        let a = h.next(0).await.unwrap();
        assert!(h.next(a.seq).await.unwrap().seq > a.seq);
        tokio::time::sleep(LINGER + Duration::from_millis(300)).await;
        let idle = n.load(Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(n.load(Ordering::Relaxed), idle);
        // The old picture is not handed out; a new one is fetched first.
        assert!(h.next(0).await.unwrap().at.elapsed() < CURRENT);
    }

    #[derive(Default)]
    struct Helped {
        helper: Helper,
        script: String,
        ready: std::path::PathBuf,
        n: u32,
    }

    impl Source for Helped {
        fn fetch(&mut self) -> Result<Vec<u8>> {
            self.helper.keep_running(|| {
                let mut c = Command::new("bash");
                c.args(["-c", &self.script]);
                Ok(c)
            })?;
            anyhow::ensure!(self.ready.exists(), "not ready");
            self.n += 1;
            Ok([&[0xFF, 0xD8][..], &self.n.to_le_bytes()].concat())
        }
        fn rest(&mut self) {
            self.helper.stop();
        }
    }

    #[tokio::test]
    async fn a_helper_runs_only_while_somebody_watches() {
        let d = tempfile::tempdir().unwrap();
        let (log, ready) = (d.path().join("log"), d.path().join("ready"));
        let script = format!(
            "echo start >> {0}; touch {1}; trap 'echo stop >> {0}; rm {1}; exit' TERM; while :; do sleep 0.05; done",
            log.display(),
            ready.display()
        );
        let h = Handle::start(Helped {
            script,
            ready,
            ..Default::default()
        })
        .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!log.exists());
        let p = h.next(0).await.unwrap();
        h.next(p.seq).await.unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "start\n");
        tokio::time::sleep(LINGER + Duration::from_millis(700)).await;
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "start\nstop\n");

        let h = Handle::start(Helped {
            script: "exit 1".into(),
            ..Default::default()
        })
        .unwrap();
        let e = h.next(0).await.unwrap_err();
        assert!(e.contains("another program") || e == "not ready", "{e}");
    }

    #[tokio::test]
    async fn a_frozen_or_broken_camera_gives_no_picture() {
        let h = Handle::start(|| Ok(vec![0xFF, 0xD8, 1])).unwrap();
        let first = h.next(0).await.unwrap();
        let e = h.next(first.seq).await.unwrap_err();
        assert!(e.contains("frozen"), "{e}");
        let h = Handle::start(|| anyhow::bail!("no signal")).unwrap();
        assert_eq!(h.next(0).await.unwrap_err(), "no signal");
        assert!(Handle::default().next(0).await.is_err());
    }
}
