// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Read-only access to a Unitree G1 on its internal network.
//!
//! There is deliberately no function here that publishes a message or names an
//! arbitrary API: see `cpp/shim.h`. All `unsafe` code of the project is in this file.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::OnceLock;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Motor {
    pub q: f32,
    pub dq: f32,
    pub tau: f32,
    pub vol: f32,
    /// `[0]` is the motor itself, `[1]` follows the current.
    pub temperature: [i16; 2],
    pub state: u32,
    pub mode: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Imu {
    /// w, x, y, z
    pub quat: [f32; 4],
    pub gyro: [f32; 3],
    pub acc: [f32; 3],
    pub rpy: [f32; 3],
    pub temperature: i16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Low {
    pub motor: [Motor; 35],
    pub imu: Imu,
    pub version: [u32; 2],
    pub tick: u32,
    pub mode_pr: u8,
    pub mode_machine: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Battery {
    pub cell_mv: [u16; 40],
    pub voltage: [u32; 3],
    pub current: i32,
    pub state: [u32; 5],
    pub temperature: [i16; 12],
    pub cycle: u16,
    pub soc: u8,
    pub soh: u8,
    pub version_high: u8,
    pub version_low: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Board {
    pub value: [f32; 6],
    pub state: [u32; 6],
    pub fan: [u16; 6],
    pub temperature: [i16; 6],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Hand {
    pub motor: [Motor; 8],
    pub pressure: [[f32; 12]; 12],
    pub error: [u32; 2],
    pub power_v: f32,
    pub power_a: f32,
    pub n_motor: u32,
    pub n_pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Odom {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub yaw_speed: f32,
    pub body_height: f32,
    pub quat: [f32; 4],
    pub error_code: u32,
}

#[derive(Debug, Clone, Copy)]
pub enum Event<'a> {
    Low(&'a Low),
    Battery(&'a Battery),
    Board(&'a Board),
    TorsoImu(&'a Imu),
    HandLeft(&'a Hand),
    HandRight(&'a Hand),
    Odom(&'a Odom),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Topic {
    Low = 0,
    Battery = 1,
    Board = 2,
    TorsoImu = 3,
    HandLeft = 4,
    HandRight = 5,
    Odom = 6,
}

/// Every request this library can make. All are getters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Query {
    FsmId = 0,
    Services = 1,
    MotionMode = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The SDK or this library failed.
    Local(String),
    /// The request was made but the robot or the SDK returned a non-zero code.
    Code(i32),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Local(m) => f.write_str(m),
            Error::Code(c) => write!(f, "robot returned code {c}"),
        }
    }
}
impl std::error::Error for Error {}

type Callback = extern "C" fn(i32, *const c_void, u64);
extern "C" {
    fn g1_open(iface: *const c_char, cb: Callback, err: *mut c_char, len: usize) -> i32;
    fn g1_subscribe(t: i32, name: *const c_char, ms: u32, err: *mut c_char, len: usize) -> i32;
    fn g1_query(q: i32, r: *mut c_char, rl: usize, err: *mut c_char, len: usize) -> i32;
    fn g1_picture(d: *mut u8, cap: usize, n: *mut usize, err: *mut c_char, len: usize) -> i32;
    fn g1_sizeof(topic: i32) -> usize;
}

type Handler = Box<dyn Fn(Event<'_>, u64) + Send + Sync>;
static HANDLER: OnceLock<Handler> = OnceLock::new();

extern "C" fn trampoline(topic: i32, data: *const c_void, received: u64) {
    let Some(handler) = HANDLER.get() else { return };
    if data.is_null() {
        return;
    }
    // SAFETY: shim.cpp passes the struct that belongs to `topic`, valid for the
    // duration of this call. `Robot::open` has checked that the sizes agree.
    let event = unsafe {
        match topic {
            0 => Event::Low(&*data.cast()),
            1 => Event::Battery(&*data.cast()),
            2 => Event::Board(&*data.cast()),
            3 => Event::TorsoImu(&*data.cast()),
            4 => Event::HandLeft(&*data.cast()),
            5 => Event::HandRight(&*data.cast()),
            6 => Event::Odom(&*data.cast()),
            _ => return,
        }
    };
    // A panic must not unwind into C++.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(event, received)));
}

fn cstring(s: &str) -> Result<CString, Error> {
    CString::new(s).map_err(|_| Error::Local("text contains a NUL byte".into()))
}

fn text(buf: &[u8]) -> String {
    CStr::from_bytes_until_nul(buf)
        .map_or_else(|_| String::new(), |s| s.to_string_lossy().into_owned())
}

fn check(code: i32, err: &[u8]) -> Result<(), Error> {
    match (code, text(err)) {
        (0, _) => Ok(()),
        (c, m) if m.is_empty() => Err(Error::Code(c)),
        (_, m) => Err(Error::Local(m)),
    }
}

/// The connection to the robot. One per process; it lives until the process ends.
#[derive(Debug, Clone)]
pub struct Robot(());

impl Robot {
    /// `handler` runs on SDK threads and must return quickly.
    /// Its second argument counts all messages received on that topic.
    pub fn open(
        iface: &str,
        handler: impl Fn(Event<'_>, u64) + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let expected = [
            size_of::<Low>(),
            size_of::<Battery>(),
            size_of::<Board>(),
            size_of::<Imu>(),
            size_of::<Hand>(),
            size_of::<Hand>(),
            size_of::<Odom>(),
        ];
        for (topic, want) in (0..).zip(expected) {
            // SAFETY: pure function without pointers.
            let got = unsafe { g1_sizeof(topic) };
            if got != want {
                return Err(Error::Local(format!(
                    "layout mismatch on topic {topic}: {got} != {want}"
                )));
            }
        }
        let iface = cstring(iface)?;
        HANDLER
            .set(Box::new(handler))
            .map_err(|_| Error::Local("already open".into()))?;
        let mut err = [0u8; 256];
        // SAFETY: both pointers are valid for the call and the buffer length is correct.
        let code = unsafe {
            g1_open(
                iface.as_ptr(),
                trampoline,
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        check(code, &err).map(|()| Self(()))
    }

    /// Delivers at most one message per `min_interval_ms` to the handler.
    pub fn subscribe(&self, topic: Topic, name: &str, min_interval_ms: u32) -> Result<(), Error> {
        let name = cstring(name)?;
        let mut err = [0u8; 256];
        // SAFETY: as above.
        let code = unsafe {
            g1_subscribe(
                topic as i32,
                name.as_ptr(),
                min_interval_ms,
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        check(code, &err)
    }

    /// The newest picture of the head camera as JPEG. Blocks for at most about one second.
    pub fn picture(&self) -> Result<Vec<u8>, Error> {
        let mut err = [0u8; 256];
        let mut data = vec![0u8; 4 * 1024 * 1024];
        let mut size = 0;
        // SAFETY: as above; `size` is written only on success and never exceeds the buffer.
        let code = unsafe {
            g1_picture(
                data.as_mut_ptr(),
                data.len(),
                &mut size,
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        check(code, &err)?;
        Ok(data[..size].to_vec())
    }

    /// Asks the robot a question. Blocks for at most about one second.
    pub fn query(&self, query: Query) -> Result<String, Error> {
        let mut err = [0u8; 256];
        let mut reply = vec![0u8; 64 * 1024];
        // SAFETY: as above.
        let code = unsafe {
            g1_query(
                query as i32,
                reply.as_mut_ptr().cast(),
                reply.len(),
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        check(code, &err).map(|()| text(&reply))
    }
}
