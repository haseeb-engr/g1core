// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Continuous recording to MCAP files. Runs on its own thread; if the disk is
//! slow or full, recording suffers and nothing else does.
//!
//! A file is named `*.mcap.part` while it is written. After a crash it stays
//! readable up to the last two seconds and is renamed at the next start.

use crate::config;
use crate::contract::{RecorderStatus, Topic};
use crate::store::{Sample, Store};
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const QUEUE: usize = 2048;
const FLUSH_EVERY: Duration = Duration::from_secs(2);
const CHECK_DISK_EVERY: Duration = Duration::from_secs(10);
const PREFIX: &str = "g1-";

#[derive(Debug, Clone, Default)]
pub struct Handle {
    status: Arc<Mutex<RecorderStatus>>,
    dir: Option<PathBuf>,
}

/// Ends the recording properly. Dropping it without `finish` loses nothing but
/// the index of the last file.
#[derive(Debug)]
pub struct Guard {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

impl Guard {
    pub fn finish(self) {
        let _ = self.stop.send(());
        if self.thread.join().is_err() {
            tracing::error!("recorder thread had failed");
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Recording {
    pub name: String,
    pub bytes: u64,
    /// Still being written.
    pub active: bool,
}

impl Handle {
    pub fn disabled(reason: &str) -> Self {
        let h = Self::default();
        h.set(|s| s.note = Some(reason.into()));
        h
    }

    fn set(&self, f: impl FnOnce(&mut RecorderStatus)) {
        f(&mut self.status.lock().unwrap_or_else(PoisonError::into_inner));
    }

    pub fn status(&self, dropped: u64) -> RecorderStatus {
        let mut s = self
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        s.dropped = dropped;
        s
    }

    /// Newest first.
    pub fn list(&self) -> Vec<Recording> {
        let mut v = self.dir.as_deref().map(scan).unwrap_or_default();
        v.reverse();
        v
    }

    /// Path of a recording, only if `name` is exactly one of the listed files.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let known = self.list().into_iter().any(|r| r.name == name);
        known.then(|| self.dir.as_ref().map(|d| d.join(name)))?
    }
}

/// Our own recordings in `dir`, oldest first. Names start with the time.
fn scan(dir: &Path) -> Vec<Recording> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut v: Vec<Recording> = entries
        .filter_map(|e| {
            let e = e.ok()?;
            let name = e.file_name().into_string().ok()?;
            let active = name.ends_with(".mcap.part");
            let ours = name.starts_with(PREFIX) && (active || name.ends_with(".mcap"));
            let meta = e.metadata().ok()?;
            (ours && meta.is_file()).then_some(Recording {
                name,
                bytes: meta.len(),
                active,
            })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn free_mb(dir: &Path) -> Result<u64> {
    let s = rustix::fs::statvfs(dir)?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize) / 1_000_000)
}

/// Deletes the oldest finished recordings until the total fits.
fn prune(dir: &Path, max_bytes: u64) -> u64 {
    let files = scan(dir);
    let mut total: u64 = files.iter().map(|f| f.bytes).sum();
    for f in files.iter().filter(|f| !f.active) {
        if total <= max_bytes {
            break;
        }
        match std::fs::remove_file(dir.join(&f.name)) {
            Ok(()) => {
                tracing::info!("deleted oldest recording {}", f.name);
                total -= f.bytes;
            }
            Err(e) => tracing::warn!("cannot delete {}: {e}", f.name),
        }
    }
    total
}

/// Readable only by the user who runs the program, whatever the system default.
fn private() -> std::fs::OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = File::options();
    o.write(true).create_new(true).mode(0o600);
    o
}

fn finished_name(part: &Path, suffix: &str) -> PathBuf {
    let name = part.file_name().unwrap_or_default().to_string_lossy();
    part.with_file_name(name.replace(".mcap.part", &format!("{suffix}.mcap")))
}

/// Reports the end of the recorder thread, however it ends.
struct EndNotice {
    handle: Handle,
    finished: bool,
}
impl Drop for EndNotice {
    fn drop(&mut self) {
        let note = if self.finished {
            "stopped"
        } else {
            "the recorder failed; restart g1core"
        };
        self.handle.set(|s| {
            s.recording = false;
            s.file = None;
            s.note = Some(note.into());
        });
    }
}

struct Segment {
    writer: mcap::Writer<BufWriter<File>>,
    channels: HashMap<Topic, u16>,
    path: PathBuf,
    started: Instant,
    flushed: Instant,
}

impl Segment {
    fn create(dir: &Path, info: &BTreeMap<String, String>) -> Result<Self> {
        let stamp = jiff::Timestamp::now()
            .strftime("%Y%m%dT%H%M%SZ")
            .to_string();
        let mut n = 0;
        let (path, file) = loop {
            let extra = if n == 0 {
                String::new()
            } else {
                format!("-{n}")
            };
            let path = dir.join(format!("{PREFIX}{stamp}{extra}.mcap.part"));
            let taken = finished_name(&path, "").exists();
            match private().open(&path) {
                Ok(f) if !taken => break (path, f),
                Ok(_) => std::fs::remove_file(&path)?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
            }
            n += 1;
        };
        let mut writer = mcap::WriteOptions::new()
            .library(concat!("g1core ", env!("CARGO_PKG_VERSION")))
            .chunk_size(Some(256 * 1024))
            .create(BufWriter::new(file))?;
        writer.write_metadata(&mcap::records::Metadata {
            name: "g1core".into(),
            metadata: info.clone(),
        })?;
        let now = Instant::now();
        Ok(Self {
            writer,
            channels: HashMap::new(),
            path,
            started: now,
            flushed: now,
        })
    }

    fn write(&mut self, s: &Sample) -> Result<()> {
        let id = match self.channels.get(&s.topic) {
            Some(id) => *id,
            None => {
                let schema = serde_json::to_vec(&s.topic.schema())?;
                let sid = self.writer.add_schema(
                    &format!("g1core.v1.{}", s.topic.name()),
                    "jsonschema",
                    &schema,
                )?;
                let id = self
                    .writer
                    .add_channel(sid, s.topic.name(), "json", &BTreeMap::new())?;
                self.channels.insert(s.topic, id);
                id
            }
        };
        let header = mcap::records::MessageHeader {
            channel_id: id,
            sequence: s.seq as u32,
            log_time: s.t_ns,
            publish_time: s.t_ns,
        };
        self.writer
            .write_to_known_channel(&header, s.data.get().as_bytes())?;
        if self.flushed.elapsed() > FLUSH_EVERY {
            self.writer.flush()?;
            self.flushed = Instant::now();
        }
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        self.writer.finish()?;
        self.writer
            .into_inner()
            .into_inner()
            .map_err(|e| e.into_error())?
            .sync_all()?;
        std::fs::rename(&self.path, finished_name(&self.path, ""))?;
        Ok(())
    }
}

struct Worker {
    dir: PathBuf,
    cfg: config::Recorder,
    info: BTreeMap<String, String>,
    handle: Handle,
    segment: Option<Segment>,
    paused: bool,
    checked: Option<Instant>,
}

impl Worker {
    fn pause(&mut self, why: String) {
        if !self.paused {
            tracing::warn!("recording paused: {why}");
        }
        self.paused = true;
        self.close();
        self.handle.set(|s| {
            s.recording = false;
            s.file = None;
            s.note = Some(why);
        });
    }

    fn close(&mut self) {
        if let Some(seg) = self.segment.take() {
            let path = seg.path.clone();
            if let Err(e) = seg.finish() {
                tracing::warn!("closing {}: {e:#}", path.display());
            }
        }
    }

    fn housekeeping(&mut self) {
        if self.checked.is_some_and(|t| t.elapsed() < CHECK_DISK_EVERY) {
            return;
        }
        self.checked = Some(Instant::now());
        let total = prune(&self.dir, self.cfg.max_total_mb * 1_000_000);
        self.handle
            .set(|s| s.total_mb = (total as f32 / 1e5).round() / 10.0);
        match free_mb(&self.dir) {
            Ok(mb) if mb >= self.cfg.min_free_mb => self.paused = false,
            Ok(mb) => self.pause(format!("only {mb} MB free on the disk")),
            Err(e) => self.pause(format!("cannot check the disk: {e}")),
        }
    }

    fn record(&mut self, s: &Sample) {
        self.housekeeping();
        if self.paused {
            return;
        }
        let limit = Duration::from_secs(self.cfg.minutes_per_file * 60);
        if self
            .segment
            .as_ref()
            .is_some_and(|seg| seg.started.elapsed() > limit)
        {
            self.close();
        }
        let result = match &mut self.segment {
            Some(seg) => seg.write(s),
            None => Segment::create(&self.dir, &self.info).and_then(|mut seg| {
                seg.write(s)?;
                let name = seg
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
                self.handle.set(|st| {
                    st.recording = true;
                    st.note = None;
                    st.file = name;
                });
                self.segment = Some(seg);
                Ok(())
            }),
        };
        if let Err(e) = result {
            // Tried again at the next disk check.
            self.pause(format!("writing failed: {e:#}"));
        }
    }
}

/// Starts recording everything published in `store`.
pub fn start(
    store: &Store,
    dir: PathBuf,
    cfg: config::Recorder,
    info: BTreeMap<String, String>,
) -> Result<(Handle, Guard)> {
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    for old in scan(&dir).iter().filter(|r| r.active) {
        let p = dir.join(&old.name);
        std::fs::rename(&p, finished_name(&p, "-incomplete"))?;
        tracing::warn!("{} was not closed properly; kept as incomplete", old.name);
    }
    let (tx, rx) = mpsc::sync_channel::<Arc<Sample>>(QUEUE);
    let (stop, stopped) = mpsc::channel();
    let handle = Handle {
        status: Arc::default(),
        dir: Some(dir.clone()),
    };
    let mut w = Worker {
        dir,
        cfg,
        info,
        handle: handle.clone(),
        segment: None,
        paused: false,
        checked: None,
    };
    let thread = std::thread::Builder::new()
        .name("recorder".into())
        .spawn(move || {
            let mut end = EndNotice {
                handle: w.handle.clone(),
                finished: false,
            };
            while stopped.try_recv().is_err() {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(s) => w.record(&s),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            while let Ok(s) = rx.try_recv() {
                w.record(&s);
            }
            w.close();
            end.finished = true;
        })?;
    store.set_tap(tx);
    Ok((handle, Guard { stop, thread }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> config::Recorder {
        config::Recorder {
            min_free_mb: 0,
            ..Default::default()
        }
    }

    fn read(path: &Path) -> Vec<(String, u32)> {
        let buf = std::fs::read(path).unwrap();
        mcap::MessageStream::new_with_options(&buf, mcap::read::Options::IgnoreEndMagic.into())
            .unwrap()
            .map_while(|m| m.ok())
            .map(|m| (m.channel.topic.clone(), m.sequence))
            .collect()
    }

    #[test]
    fn records_everything_and_closes_the_file() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::default();
        let (h, g) = start(&store, d.path().into(), cfg(), BTreeMap::new()).unwrap();
        for i in 0..50 {
            store.publish(Topic::Odom, &i);
            store.publish(Topic::Imu, &i);
        }
        g.finish();
        let l = h.list();
        assert_eq!((l.len(), l[0].active), (1, false));
        let mode = std::os::unix::fs::MetadataExt::mode(
            &std::fs::metadata(d.path().join(&l[0].name)).unwrap(),
        );
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(read(&h.path(&l[0].name).unwrap()).len(), 100);
        assert!(h.path("../robot_id").is_none());
    }

    #[test]
    fn pauses_when_the_disk_is_nearly_full() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::default();
        let c = config::Recorder {
            min_free_mb: u64::MAX,
            ..Default::default()
        };
        let (h, g) = start(&store, d.path().into(), c, BTreeMap::new()).unwrap();
        store.publish(Topic::Odom, &1);
        let start = Instant::now();
        while h.status(0).note.is_none() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let s = h.status(0);
        assert!(!s.recording && s.note.unwrap().contains("free"));
        g.finish();
        assert!(h.list().is_empty());
    }

    #[test]
    fn a_failed_recorder_thread_is_reported() {
        let handle = Handle::default();
        handle.set(|s| s.recording = true);
        let h = handle.clone();
        let t = std::thread::spawn(move || {
            let _end = EndNotice {
                handle: h,
                finished: false,
            };
            panic!("expected in this test");
        });
        assert!(t.join().is_err());
        let s = handle.status(0);
        assert!(!s.recording && s.note.unwrap().contains("failed"));
    }

    #[test]
    fn a_crashed_recording_stays_readable() {
        let d = tempfile::tempdir().unwrap();
        let mut seg = Segment::create(d.path(), &BTreeMap::new()).unwrap();
        let store = Store::default();
        store.publish(Topic::Odom, &1);
        seg.write(&store.latest(Topic::Odom).unwrap()).unwrap();
        seg.writer.flush().unwrap();
        std::mem::forget(seg); // power cut
        let (h, g) = start(&store, d.path().into(), cfg(), BTreeMap::new()).unwrap();
        let name = h.list()[0].name.clone();
        assert!(name.ends_with("-incomplete.mcap"), "{name}");
        assert_eq!(read(&d.path().join(name)).len(), 1);
        g.finish();
    }

    #[test]
    fn prune_removes_oldest_and_only_our_files() {
        let d = tempfile::tempdir().unwrap();
        for n in ["g1-1.mcap", "g1-2.mcap", "g1-3.mcap.part", "holiday.mcap"] {
            std::fs::write(d.path().join(n), [0u8; 100]).unwrap();
        }
        assert_eq!(prune(d.path(), 200), 200);
        let left: Vec<_> = scan(d.path()).into_iter().map(|r| r.name).collect();
        assert_eq!(left, ["g1-2.mcap", "g1-3.mcap.part"]);
        assert!(d.path().join("holiday.mcap").exists());
    }
}
