// SPDX-License-Identifier: Apache-2.0
//! Monitoring agent for the Unitree G1. Read only: see `docs/api.md`.
#![forbid(unsafe_code)]

pub mod access;
pub mod api;
pub mod camera;
pub mod cameras;
pub mod config;
pub mod contract;
pub mod hands;
pub mod health;
pub mod mcp;
pub mod net;
pub mod recorder;
pub mod source;
pub mod store;
pub mod update;
pub mod usb_camera;

/// Credit, shown wherever the program introduces itself.
pub const DEVELOPER: &str = "Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>";
