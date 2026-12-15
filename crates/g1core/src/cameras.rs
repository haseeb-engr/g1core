// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! All cameras of the robot: the head camera and whatever else is plugged in.

use crate::camera::Handle;
use crate::usb_camera::{Finder, UsbCamera, UsbSource};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const HEAD: &str = "head";
/// The G1's own head camera, a RealSense D435i, by its USB name.
const HEAD_USB_NAME: &str = "435i";
/// For all cameras together. One picture is up to 200 KB, so streams are the
/// heaviest load there is.
const MAX_STREAMS: usize = 6;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct About {
    /// Stays the same as long as the camera stays in its USB socket.
    pub id: String,
    pub name: String,
}

/// The head camera among all USB cameras.
pub fn head_of(all: &[UsbCamera]) -> Option<&UsbCamera> {
    all.iter().find(|c| c.name.contains(HEAD_USB_NAME))
}

#[derive(Debug)]
enum Others {
    Fixed(Vec<(About, Handle)>),
    Usb {
        finder: Finder,
        started: Mutex<HashMap<String, Handle>>,
    },
}

#[derive(Debug)]
struct Inner {
    head: Handle,
    others: Others,
    streams: Arc<Semaphore>,
}

/// The default has no camera.
#[derive(Debug, Clone, Default)]
pub struct Cameras(Option<Arc<Inner>>);

impl Cameras {
    fn new(head: Handle, others: Others) -> Self {
        Self(Some(Arc::new(Inner {
            head,
            others,
            streams: Arc::new(Semaphore::new(MAX_STREAMS)),
        })))
    }

    pub fn fixed(head: Handle, others: Vec<(About, Handle)>) -> Self {
        Self::new(head, Others::Fixed(others))
    }

    /// The head camera and every other USB camera, also those plugged in later.
    pub fn with_usb(head: Handle) -> Self {
        let others = Others::Usb {
            finder: Finder::default(),
            started: Mutex::default(),
        };
        Self::new(head, others)
    }

    pub fn exist(&self) -> bool {
        self.0.is_some()
    }

    /// The head camera is always the first.
    pub fn list(&self) -> Vec<About> {
        let Some(i) = &self.0 else {
            return Vec::new();
        };
        let mut out = vec![About {
            id: HEAD.into(),
            name: "Head camera".into(),
        }];
        match &i.others {
            Others::Fixed(all) => out.extend(all.iter().map(|(a, _)| a.clone())),
            Others::Usb { finder, .. } => out.extend(not_the_head(finder.cameras())),
        }
        out
    }

    /// `None` means the head camera.
    pub fn get(&self, id: Option<&str>) -> Option<Handle> {
        let i = self.0.as_ref()?;
        let id = id.unwrap_or(HEAD);
        if id == HEAD {
            return Some(i.head.clone());
        }
        match &i.others {
            Others::Fixed(all) => all.iter().find(|(a, _)| a.id == id).map(|(_, h)| h.clone()),
            Others::Usb { finder, started } => {
                let mut started = started.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(h) = started.get(id) {
                    return Some(h.clone());
                }
                not_the_head(finder.cameras()).find(|a| a.id == id)?;
                let socket = id.strip_prefix("usb-")?.to_owned();
                let h = Handle::start(UsbSource::new(socket)).ok()?;
                started.insert(id.to_owned(), h.clone());
                Some(h)
            }
        }
    }

    /// A place for one stream; `None` if all are taken.
    pub fn stream_place(&self) -> Option<OwnedSemaphorePermit> {
        self.0.as_ref()?.streams.clone().try_acquire_owned().ok()
    }
}

fn not_the_head(all: Vec<UsbCamera>) -> impl Iterator<Item = About> {
    let head = head_of(&all).map(|c| c.socket.clone());
    all.into_iter()
        .filter(move |c| Some(&c.socket) != head.as_ref())
        .map(|c| About {
            id: format!("usb-{}", c.socket),
            name: c.name,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_or_many_cameras() {
        let cam = |socket: &str, name: &str| UsbCamera {
            socket: socket.into(),
            name: name.into(),
            path: "/dev/video0".into(),
        };
        let head = cam("2-3", "Intel(R) RealSense(TM) Depth Camera 435i");
        assert_eq!(not_the_head(vec![head.clone()]).count(), 0);
        let all = vec![cam("1-2.1", "JR0002"), cam("1-2.2", "JR0002"), head];
        assert_eq!(head_of(&all).unwrap().socket, "2-3");
        let ids: Vec<_> = not_the_head(all).map(|a| a.id).collect();
        assert_eq!(ids, ["usb-1-2.1", "usb-1-2.2"]);
        assert!(head_of(&[cam("1-1", "RealSense Depth Camera 435")]).is_none());
        assert!(Cameras::default().list().is_empty());
    }
}
