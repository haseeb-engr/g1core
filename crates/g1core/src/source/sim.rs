// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! A made-up robot for trying the software without one. It imitates the data,
//! not the physics: do not use it to judge how a real robot would behave.

use crate::cameras::{About, Cameras};
use crate::contract::{
    Battery, Imu, Joints, Mode, Motors, Odom, Service, Services, Topic, JOINT_NAMES,
};
use crate::store::Store;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Fault {
    /// Battery almost empty.
    LowBattery,
    /// One knee motor overheats.
    HotMotor,
    /// All data stops after ten seconds.
    Silence,
}

/// The same drawing again and again, with a counter after the end of the JPEG
/// data so that it counts as a new picture.
pub fn cameras() -> anyhow::Result<Cameras> {
    let second = About {
        id: "usb-1-1".into(),
        name: "Simulated second camera".into(),
    };
    Ok(Cameras::fixed(camera()?, vec![(second, camera()?)]))
}

fn camera() -> anyhow::Result<crate::camera::Handle> {
    let mut n = 0u32;
    crate::camera::Handle::start(move || {
        n += 1;
        Ok([&include_bytes!("test-picture.jpg")[..], &n.to_le_bytes()].concat())
    })
}

pub async fn run(store: Arc<Store>, fault: Option<Fault>) {
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut n = 0u64;
    loop {
        tick.tick().await;
        if fault == Some(Fault::Silence) && n > 200 {
            std::future::pending::<()>().await;
        }
        step(&store, n, fault);
        n += 1;
    }
}

fn step(store: &Store, n: u64, fault: Option<Fault>) {
    let t = n as f32 * 0.05;
    let wave = |i: usize| (t * 0.8 + i as f32 * 0.7).sin();
    let count = JOINT_NAMES.len();
    let base = |i: usize| match JOINT_NAMES[i] {
        "left_knee" | "right_knee" => 0.35,
        "left_hip_pitch" | "right_hip_pitch" => -0.18,
        "left_elbow" | "right_elbow" => 0.9,
        _ => 0.0,
    };
    store.publish(
        Topic::Joints,
        &Joints {
            q: (0..count).map(|i| Some(base(i) + 0.03 * wave(i))).collect(),
            dq: (0..count)
                .map(|i| Some(0.024 * (t * 0.8 + i as f32 * 0.7).cos()))
                .collect(),
            tau: (0..count).map(|i| Some(2.0 * wave(i + 3))).collect(),
        },
    );
    let (roll, pitch) = (0.01 * wave(0), 0.02 * wave(2));
    let imu = Imu {
        quat_wxyz: [1.0, roll / 2.0, pitch / 2.0, 0.0],
        rpy: [roll, pitch, 0.0],
        gyro: [0.0; 3],
        accel: [0.0, 0.0, 9.81],
        temperature_c: Some(45),
    };
    store.publish(Topic::Imu, &imu);
    store.publish(Topic::TorsoImu, &imu);
    store.publish(
        Topic::Odom,
        &Odom {
            position: [0.0; 3],
            velocity: [0.0; 3],
            yaw_speed: 0.0,
            body_height_m: 0.74,
        },
    );
    if n.is_multiple_of(20) {
        let hot = |i: usize| fault == Some(Fault::HotMotor) && JOINT_NAMES[i] == "left_knee";
        store.publish(
            Topic::Motors,
            &Motors {
                temperature_c: (0..count)
                    .map(|i| {
                        Some(if hot(i) {
                            60 + (n / 20).min(30) as i16
                        } else {
                            32 + (i % 9) as i16
                        })
                    })
                    .collect(),
                voltage_v: vec![Some(49.5); count],
                status: vec![Some(0); count],
            },
        );
        let start = if fault == Some(Fault::LowBattery) {
            14
        } else {
            82
        };
        let charge_pct = start - (n / 20 / 60).min(start - 1) as u8 as u64;
        store.publish(
            Topic::Battery,
            &Battery {
                charge_pct: charge_pct as u8,
                health_pct: 100,
                cycles: 6,
                voltage_v: 49.4,
                current_a: -4.0 + wave(1),
                cells_v: vec![3.8; 13],
                temperature_c: vec![24, 23, 23, 25],
            },
        );
        store.publish(
            Topic::Mode,
            &Mode {
                fsm_id: Some(4),
                fsm_name: Some(crate::contract::fsm_name(4).into()),
                motion_service: Some("ai".into()),
                mode_machine: Some(5),
                error: None,
            },
        );
    }
    if n.is_multiple_of(100) {
        let s = |name: &str, status| Service {
            name: name.into(),
            status,
            running: Some(status == 0),
        };
        store.publish(
            Topic::Services,
            &Services {
                services: vec![s("ai_sport", 0), s("lidar_driver", 1)],
            },
        );
    }
}
