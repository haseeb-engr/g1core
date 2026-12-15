// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Pictures of the robot's head camera.
//!
//! Pictures are fetched only while somebody is watching, are never stored, and
//! one that has stopped changing is never passed on as current.

use anyhow::Result;
use axum::body::Bytes;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};

/// Keeps fetching this long after the last wish for a picture.
const LINGER: Duration = Duration::from_secs(3);
/// The G1 makes 15 pictures a second; asking a little more often misses none.
const PERIOD: Duration = Duration::from_millis(50);
/// Two real pictures are never identical, so this long means a frozen camera.
const FROZEN: Duration = Duration::from_secs(2);
const CURRENT: Duration = Duration::from_millis(300);
const WAIT: Duration = Duration::from_secs(4);
/// One picture is about 200 KB, so streams are the heaviest load there is.
const MAX_STREAMS: usize = 4;

#[derive(Debug)]
pub struct Picture {
    pub seq: u64,
    /// Wall clock when the picture was asked for. The exposure was up to about
    /// 0.1 s earlier; the robot does not report it.
    pub t_ns: u64,
    pub at: Instant,
    pub jpeg: Bytes,
}

#[derive(Debug)]
struct Inner {
    wanted: Mutex<Option<Instant>>,
    wake: Condvar,
    latest: watch::Sender<Option<Arc<Picture>>>,
    problem: Mutex<Option<String>>,
    streams: Arc<Semaphore>,
}

/// The default has no camera.
#[derive(Debug, Clone, Default)]
pub struct Handle(Option<Arc<Inner>>);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Inner {
    fn wait_until_wanted(&self) -> bool {
        let mut w = lock(&self.wanted);
        let mut slept = false;
        while w.is_none_or(|t| t.elapsed() > LINGER) {
            slept = true;
            w = self.wake.wait(w).unwrap_or_else(PoisonError::into_inner);
        }
        slept
    }

    fn run(&self, mut fetch: impl FnMut() -> Result<Vec<u8>>) {
        let mut last = Vec::new();
        let mut changed = Instant::now();
        let mut seq = 0;
        loop {
            if self.wait_until_wanted() {
                changed = Instant::now();
            }
            let at = Instant::now();
            let t_ns = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64);
            match fetch() {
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
    /// `fetch` returns the newest JPEG picture and may block for a moment.
    pub fn start(fetch: impl FnMut() -> Result<Vec<u8>> + Send + 'static) -> Result<Self> {
        let inner = Arc::new(Inner {
            wanted: Mutex::default(),
            wake: Condvar::new(),
            latest: watch::Sender::new(None),
            problem: Mutex::default(),
            streams: Arc::new(Semaphore::new(MAX_STREAMS)),
        });
        let i = inner.clone();
        std::thread::Builder::new()
            .name("camera".into())
            .spawn(move || i.run(fetch))?;
        Ok(Self(Some(inner)))
    }

    pub fn exists(&self) -> bool {
        self.0.is_some()
    }

    /// A place for one stream; `None` if all are taken.
    pub fn stream_place(&self) -> Option<OwnedSemaphorePermit> {
        self.0.as_ref()?.streams.clone().try_acquire_owned().ok()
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
