// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Finds USB cameras and reads their pictures.
//!
//! Device numbers (`/dev/video4`) change when another camera is plugged in, so
//! a camera is always found by its USB socket and its name.

use crate::camera::Source;
use anyhow::{Context, Result};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use linuxvideo::format::{FrameSizes, PixFormat, PixelFormat};
use linuxvideo::{stream::ReadStream, BufType, Device};
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const CLASS: &str = "/sys/class/video4linux";
/// Two pictures of a 30 Hz camera: taking them all keeps the newest one fresh.
const DRAIN: Duration = Duration::from_millis(40);
const SILENT: Timespec = Timespec {
    tv_sec: 2,
    tv_nsec: 0,
};

/// One device file. A camera often has several, for example for depth.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Node {
    /// The USB socket, for example "1-2.1".
    socket: String,
    number: u32,
    name: String,
}

impl Node {
    fn path(&self) -> PathBuf {
        format!("/dev/video{}", self.number).into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbCamera {
    pub socket: String,
    pub name: String,
    pub path: PathBuf,
}

fn nodes(class: &Path) -> Vec<Node> {
    let mut found: Vec<Node> = std::fs::read_dir(class)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let number = e
                .file_name()
                .to_str()?
                .strip_prefix("video")?
                .parse()
                .ok()?;
            let interface = std::fs::canonicalize(e.path().join("device")).ok()?;
            // ".../1-2.1/1-2.1:1.0"; other devices are not USB cameras.
            let usb = interface.parent()?;
            let socket = usb.file_name()?.to_str()?;
            interface
                .file_name()?
                .to_str()?
                .strip_prefix(socket)?
                .strip_prefix(':')?;
            let name = std::fs::read_to_string(usb.join("product"))
                .or_else(|_| std::fs::read_to_string(e.path().join("name")))
                .unwrap_or_default();
            Some(Node {
                socket: socket.to_owned(),
                number,
                name: name.trim().to_owned(),
            })
        })
        .collect();
    found.sort();
    found
}

/// Colour pictures we can pass on; depth and infrared have other formats.
fn colour_format(dev: &Device) -> Option<PixelFormat> {
    let all: Vec<_> = dev
        .formats(BufType::VIDEO_CAPTURE)
        .filter_map(|f| f.ok().map(|f| f.pixel_format()))
        .collect();
    [PixelFormat::MJPG, PixelFormat::YUYV]
        .into_iter()
        .find(|f| all.contains(f))
}

/// Remembers which device files give colour pictures, so that looking for
/// cameras does not open all of them every time.
#[derive(Debug, Default)]
pub struct Finder(Mutex<HashMap<Node, bool>>);

impl Finder {
    /// Every USB camera with colour pictures that is plugged in now.
    pub fn cameras(&self) -> Vec<UsbCamera> {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let nodes = nodes(Path::new(CLASS));
        known.retain(|n, _| nodes.contains(n));
        one_per_socket(nodes, |n| {
            if let Some(c) = known.get(n) {
                return *c;
            }
            let Ok(dev) = Device::open(n.path()) else {
                return false;
            };
            let colour = colour_format(&dev).is_some();
            known.insert(n.clone(), colour);
            colour
        })
    }
}

fn one_per_socket(nodes: Vec<Node>, mut colour: impl FnMut(&Node) -> bool) -> Vec<UsbCamera> {
    let mut out: Vec<UsbCamera> = Vec::new();
    for n in nodes {
        if out.last().is_some_and(|c| c.socket == n.socket) || !colour(&n) {
            continue;
        }
        out.push(UsbCamera {
            path: n.path(),
            socket: n.socket,
            name: n.name,
        });
    }
    out
}

/// The largest size up to `limit`, otherwise the smallest there is.
fn best_size(sizes: &[(u32, u32)], limit: (u32, u32)) -> Option<(u32, u32)> {
    let area = |s: &&(u32, u32)| s.0 * s.1;
    let fits = sizes.iter().filter(|s| s.0 <= limit.0 && s.1 <= limit.1);
    fits.max_by_key(area)
        .or_else(|| sizes.iter().min_by_key(area))
        .copied()
}

fn jpeg(yuyv: &[u8], width: usize, height: usize, line: usize) -> Result<Vec<u8>> {
    let line = line.max(width * 2);
    anyhow::ensure!(
        width > 1 && yuyv.len() >= line * height,
        "the camera sent an incomplete picture"
    );
    let mut pixels = Vec::with_capacity(width * height * 3);
    for row in yuyv.chunks_exact(line).take(height) {
        for p in row[..width / 2 * 4].as_chunks::<4>().0 {
            pixels.extend_from_slice(&[p[0], p[1], p[3], p[2], p[1], p[3]]);
        }
    }
    let mut out = Vec::new();
    let mut e = Encoder::new(&mut out, 80);
    e.set_sampling_factor(SamplingFactor::R_4_2_2);
    let width = u16::try_from(width / 2 * 2)?;
    e.encode(&pixels, width, u16::try_from(height)?, ColorType::Ycbcr)?;
    Ok(out)
}

struct Format {
    kind: PixelFormat,
    width: usize,
    height: usize,
    /// Bytes per line, including padding.
    line: usize,
}

struct Open {
    stream: ReadStream,
    format: Format,
}

fn open(path: &Path) -> Result<Open> {
    let dev = Device::open(path)?;
    let kind = colour_format(&dev).context("the camera has no colour pictures")?;
    let sizes = match dev.frame_sizes(kind)? {
        FrameSizes::Discrete(d) => d.iter().map(|s| (s.width(), s.height())).collect(),
        FrameSizes::Stepwise(_) | FrameSizes::Continuous(_) => vec![(640, 480)],
    };
    // Ready-made JPEG costs us nothing; the rest we have to compress.
    let limit = if kind == PixelFormat::MJPG {
        (1280, 800)
    } else {
        (848, 480)
    };
    let (w, h) = best_size(&sizes, limit).context("the camera reports no picture size")?;
    let dev = dev.video_capture(PixFormat::new(w, h, kind))?;
    let f = dev.format();
    let format = Format {
        kind: f.pixel_format(),
        width: f.width() as usize,
        height: f.height() as usize,
        line: f.bytes_per_line() as usize,
    };
    anyhow::ensure!(format.kind == kind, "the camera refused its own format");
    Ok(Open {
        stream: dev.into_stream()?,
        format,
    })
}

/// Opens the camera only while pictures are wanted.
pub struct UsbSource {
    socket: String,
    finder: Finder,
    open: Option<Open>,
}

impl UsbSource {
    pub fn new(socket: String) -> Self {
        Self {
            socket,
            finder: Finder::default(),
            open: None,
        }
    }
}

impl Open {
    fn newest(&mut self) -> Result<Vec<u8>> {
        let began = Instant::now();
        let mut raw = Vec::new();
        while raw.is_empty() || began.elapsed() < DRAIN {
            let mut fds = [PollFd::new(&self.stream, PollFlags::IN)];
            let ready = poll(&mut fds, Some(&SILENT))?;
            anyhow::ensure!(
                ready > 0 && began.elapsed() < Duration::from_secs(3),
                "the camera sends no pictures"
            );
            self.stream.dequeue(|b| {
                if !b.is_error() {
                    raw.clear();
                    raw.extend_from_slice(&b);
                }
                Ok(())
            })?;
        }
        if self.format.kind == PixelFormat::MJPG {
            return Ok(raw);
        }
        let f = &self.format;
        jpeg(&raw, f.width, f.height, f.line)
    }
}

impl Source for UsbSource {
    fn fetch(&mut self) -> Result<Vec<u8>> {
        let open = match &mut self.open {
            Some(o) => o,
            none => {
                let all = self.finder.cameras();
                let cam = all.into_iter().find(|c| c.socket == self.socket);
                let cam = cam.context("the camera is not plugged in")?;
                none.insert(open(&cam.path).map_err(|e| {
                    match e.downcast_ref::<std::io::Error>().map(|e| e.kind()) {
                        Some(std::io::ErrorKind::ResourceBusy) => {
                            anyhow::anyhow!("another program is using the camera")
                        }
                        _ => e.context("the camera could not be opened"),
                    }
                })?)
            }
        };
        let got = open.newest();
        if got.is_err() {
            self.open = None;
        }
        got
    }

    fn rest(&mut self) {
        self.open = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cameras_are_found_by_socket_and_name() {
        let d = tempfile::tempdir().unwrap();
        let class = d.path().join("class");
        let add = |n: u32, socket: &str, interface: &str, product: &str| {
            let usb = d.path().join("devices").join(socket);
            std::fs::create_dir_all(usb.join(interface)).unwrap();
            std::fs::write(usb.join("product"), format!("{product}\n")).unwrap();
            let node = class.join(format!("video{n}"));
            std::fs::create_dir_all(&node).unwrap();
            std::os::unix::fs::symlink(usb.join(interface), node.join("device")).unwrap();
        };
        add(0, "1-2.1", "1-2.1:1.0", "Wrist");
        add(1, "1-2.1", "1-2.1:1.0", "Wrist");
        add(2, "2-3", "2-3:1.0", "Depth Camera 435i");
        add(6, "2-3", "2-3:1.3", "Depth Camera 435i");
        add(10, "virtual", "loopback", "Not a USB camera");
        let all = one_per_socket(nodes(&class), |n| [0, 6].contains(&n.number));
        let short: Vec<_> = all
            .iter()
            .map(|c| (c.socket.as_str(), c.name.as_str(), c.path.to_str().unwrap()))
            .collect();
        assert_eq!(
            short,
            [
                ("1-2.1", "Wrist", "/dev/video0"),
                ("2-3", "Depth Camera 435i", "/dev/video6")
            ]
        );
        assert!(nodes(Path::new("/does/not/exist")).is_empty());
    }

    #[test]
    fn sizes_and_colours() {
        let s = [(1920, 1080), (1280, 720), (320, 240)];
        assert_eq!(best_size(&s, (1280, 800)), Some((1280, 720)));
        assert_eq!(best_size(&s[..1], (1280, 800)), Some((1920, 1080)));
        assert_eq!(best_size(&[], (1280, 800)), None);
        // With padding at the end of each line, as some cameras have.
        let grey = [128u8; 70 * 16];
        let j = jpeg(&grey, 32, 16, 70).unwrap();
        assert!(j.starts_with(&[0xFF, 0xD8]) && j.ends_with(&[0xFF, 0xD9]));
        assert!(jpeg(&grey, 64, 16, 128).is_err());
    }
}
