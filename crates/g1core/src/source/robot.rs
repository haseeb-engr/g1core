// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! The real robot, read only.

use crate::camera::{self, Helper};
use crate::cameras::{self, Cameras};
use crate::contract::{
    fsm_name, Battery, Hand, HandMotor, HandMotors, Imu, Joints, Mode, Motors, Odom, Service,
    Services, Topic, JOINT_NAMES,
};
use crate::hands;
use crate::store::Store;
use crate::usb_camera::Finder;
use anyhow::{Context, Result};
use g1_dds::{Event, Query, Robot};
use serde::Deserialize;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Pads without a sensor report exactly this value.
const NO_SENSOR: f32 = 30000.0;
const SLOW: Duration = Duration::from_secs(1);

fn joints(l: &g1_dds::Low) -> (Joints, Motors) {
    let m = &l.motor[..JOINT_NAMES.len()];
    // Robots with fewer joints leave the unused places empty.
    let present: Vec<bool> = m
        .iter()
        .map(|m| m.mode != 0 || m.vol > 0.0 || m.temperature[0] != 0)
        .collect();
    fn pick<T>(
        m: &[g1_dds::Motor],
        present: &[bool],
        f: impl Fn(&g1_dds::Motor) -> T,
    ) -> Vec<Option<T>> {
        m.iter()
            .zip(present)
            .map(|(m, p)| p.then(|| f(m)))
            .collect()
    }
    (
        Joints {
            q: pick(m, &present, |m| m.q),
            dq: pick(m, &present, |m| m.dq),
            tau: pick(m, &present, |m| m.tau),
        },
        Motors {
            temperature_c: pick(m, &present, |m| m.temperature[0]),
            voltage_v: pick(m, &present, |m| m.vol),
            status: pick(m, &present, |m| m.state),
        },
    )
}

fn imu(i: &g1_dds::Imu) -> Imu {
    Imu {
        quat_wxyz: i.quat,
        rpy: i.rpy,
        gyro: i.gyro,
        accel: i.acc,
        temperature_c: Some(i.temperature),
    }
}

fn battery(b: &g1_dds::Battery) -> Battery {
    Battery {
        charge_pct: b.soc,
        health_pct: b.soh,
        cycles: b.cycle,
        voltage_v: b.voltage[0] as f32 / 1000.0,
        current_a: b.current as f32 / 1000.0,
        cells_v: b
            .cell_mv
            .iter()
            .take_while(|v| **v > 0)
            .map(|v| f32::from(*v) / 1000.0)
            .collect(),
        // The array is longer than the number of sensors; unused places are 0.
        temperature_c: b.temperature.iter().copied().filter(|t| *t != 0).collect(),
    }
}

/// `None` on robots without this kind of hand.
fn hand_motors(l: &g1_dds::Low) -> Option<HandMotors> {
    let one = |places: [(usize, f32); 2]| {
        let motors = places.map(|(i, _)| {
            let m = &l.motor[i];
            HandMotor {
                position: (m.mode != 0).then_some(m.q),
                speed: m.dq,
                tau: m.tau,
                temperature_c: m.temperature[0],
                voltage_v: m.vol,
                status: m.state,
            }
        });
        hands::hand(motors, places.map(|p| p.1))
    };
    let present = hands::LEFT
        .iter()
        .chain(&hands::RIGHT)
        .any(|p| l.motor[p.0].vol > 0.0);
    present.then(|| HandMotors {
        left: one(hands::LEFT),
        right: one(hands::RIGHT),
    })
}

fn hand(h: &g1_dds::Hand) -> Hand {
    let motors = &h.motor[..(h.n_motor as usize).min(h.motor.len())];
    Hand {
        q: motors.iter().map(|m| m.q).collect(),
        temperature_c: motors.iter().map(|m| m.temperature[0]).collect(),
        pressure_raw: h.pressure[..(h.n_pad as usize).min(h.pressure.len())]
            .iter()
            .map(|p| p.iter().map(|v| (*v != NO_SENSOR).then_some(*v)).collect())
            .collect(),
        error: h.error,
    }
}

fn parse_fsm(reply: &str) -> Result<i32> {
    #[derive(Deserialize)]
    struct R {
        data: i32,
    }
    Ok(serde_json::from_str::<R>(reply)
        .with_context(|| format!("unexpected reply {reply:?}"))?
        .data)
}

fn parse_services(reply: &str) -> Result<Services> {
    #[derive(Deserialize)]
    struct R {
        name: String,
        status: i32,
    }
    let list: Vec<R> = serde_json::from_str(reply).context("unexpected service list")?;
    let running = |s| match s {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    };
    Ok(Services {
        services: list
            .into_iter()
            .map(|r| Service {
                running: running(r.status),
                name: r.name,
                status: r.status,
            })
            .collect(),
    })
}

fn parse_motion(reply: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct R {
        name: String,
    }
    Ok(serde_json::from_str::<R>(reply)
        .context("unexpected motion mode reply")?
        .name)
}

/// Body type number and when it was last received.
type Machine = Mutex<Option<(u8, Instant)>>;

/// Asks the questions once a second, on its own thread because they block.
/// Every field of `mode` is asked for again each time; nothing old is repeated.
fn poll(robot: &Robot, store: &Store, machine: &Machine) {
    let mut services: Option<Instant> = None;
    loop {
        let began = Instant::now();
        let fsm = robot
            .query(Query::FsmId)
            .map_err(anyhow::Error::from)
            .and_then(|r| parse_fsm(&r));
        let motion = robot
            .query(Query::MotionMode)
            .ok()
            .and_then(|r| parse_motion(&r).ok());
        let id = fsm.as_ref().ok().copied();
        let body = machine.lock().ok().and_then(|m| *m);
        store.publish(
            Topic::Mode,
            &Mode {
                fsm_id: id,
                fsm_name: id.map(|i| fsm_name(i).into()),
                motion_service: motion,
                mode_machine: body.filter(|b| b.1.elapsed() < 2 * SLOW).map(|b| b.0),
                error: fsm.err().map(|e| format!("{e:#}")),
            },
        );
        if services.is_none_or(|t| t.elapsed() > 5 * SLOW) {
            services = Some(began);
            match robot
                .query(Query::Services)
                .map_err(anyhow::Error::from)
                .and_then(|r| parse_services(&r))
            {
                Ok(s) => store.publish(Topic::Services, &s),
                Err(e) => tracing::debug!("service list: {e:#}"),
            }
        }
        std::thread::sleep(SLOW.saturating_sub(began.elapsed()));
    }
}

const VIDEO_HUB: &str = "/unitree/module/video_hub_pc4/videohub_pc4";

/// Unitree's camera service gives the pictures. It opens a fixed device number
/// and therefore fails as soon as another camera is plugged in. Then we start
/// it with the right one, only while somebody is watching.
struct HeadCamera {
    robot: Robot,
    helper: Helper,
    finder: Finder,
}

fn video_hub_runs() -> bool {
    let processes = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    processes
        .filter_map(|p| std::fs::read(p.path().join("cmdline")).ok())
        .any(|c| c.split(|b| *b == 0).next() == Some(VIDEO_HUB.as_bytes()))
}

impl camera::Source for HeadCamera {
    fn fetch(&mut self) -> Result<Vec<u8>> {
        let problem = match self.robot.picture() {
            Ok(p) => return Ok(p),
            Err(e) => e,
        };
        let finder = &self.finder;
        self.helper.keep_running(|| {
            if video_hub_runs() || !Path::new(VIDEO_HUB).exists() {
                return Err(problem.into());
            }
            let all = finder.cameras();
            let head = cameras::head_of(&all).context("the head camera was not found on USB")?;
            let mut c = std::process::Command::new(VIDEO_HUB);
            c.arg(&head.path).env(
                "CYCLONEDDS_URI",
                "/unitree/module/video_hub_pc4/cyclonedds.xml",
            );
            tracing::info!(
                "starting Unitree's camera service with {}",
                head.path.display()
            );
            Ok(c)
        })?;
        anyhow::bail!("the head camera is starting")
    }

    fn rest(&mut self) {
        self.helper.stop();
    }
}

pub fn start(store: &Arc<Store>, iface: &str) -> Result<Cameras> {
    anyhow::ensure!(
        Path::new("/sys/class/net").join(iface).exists()
            && !iface.is_empty()
            && !iface.contains('/'),
        "there is no network interface {iface:?} on this computer"
    );
    let mode_machine: Arc<Machine> = Arc::default();
    let (s, mm) = (store.clone(), mode_machine.clone());
    let last_slow = Mutex::new((None::<Instant>, None::<Instant>));
    let due = |t: &mut Option<Instant>| {
        let yes = t.is_none_or(|t| t.elapsed() >= SLOW - Duration::from_millis(20));
        if yes {
            *t = Some(Instant::now());
        }
        yes
    };
    let robot = Robot::open(iface, move |event, _received| match event {
        Event::Low(l) => {
            if let Ok(mut m) = mm.lock() {
                *m = Some((l.mode_machine, Instant::now()));
            }
            let (j, m) = joints(l);
            s.publish(Topic::Joints, &j);
            s.publish(Topic::Imu, &imu(&l.imu));
            if let Some(h) = hand_motors(l) {
                s.publish(Topic::HandMotors, &h);
            }
            if last_slow.lock().is_ok_and(|mut t| due(&mut t.0)) {
                s.publish(Topic::Motors, &m);
            }
        }
        Event::Battery(b) => {
            if last_slow.lock().is_ok_and(|mut t| due(&mut t.1)) {
                s.publish(Topic::Battery, &battery(b));
            }
        }
        Event::TorsoImu(i) => s.publish(Topic::TorsoImu, &imu(i)),
        Event::HandLeft(h) => s.publish(Topic::HandLeft, &hand(h)),
        Event::HandRight(h) => s.publish(Topic::HandRight, &hand(h)),
        Event::Odom(o) => s.publish(
            Topic::Odom,
            &Odom {
                position: o.position,
                velocity: o.velocity,
                yaw_speed: o.yaw_speed,
                body_height_m: o.body_height,
            },
        ),
        Event::Board(_) => {}
    })
    .context("connecting to the robot")?;

    // The "lf" topics carry the same content at 20 Hz; the full-rate ones cost
    // more than ten times the processor time.
    for (topic, name, min_ms) in [
        (g1_dds::Topic::Low, "rt/lf/lowstate", 0),
        (g1_dds::Topic::Battery, "rt/lf/bmsstate", 0),
        (g1_dds::Topic::TorsoImu, "rt/lf/secondary_imu", 0),
        (g1_dds::Topic::HandLeft, "rt/dex3/left/state", 45),
        (g1_dds::Topic::HandRight, "rt/dex3/right/state", 45),
        (g1_dds::Topic::Odom, "rt/odommodestate", 45),
    ] {
        robot
            .subscribe(topic, name, min_ms)
            .with_context(|| format!("subscribing to {name}"))?;
    }
    let head = camera::Handle::start(HeadCamera {
        robot: robot.clone(),
        helper: Helper::default(),
        finder: Finder::default(),
    })?;
    let store = store.clone();
    std::thread::Builder::new()
        .name("queries".into())
        .spawn(move || poll(&robot, &store, &mode_machine))?;
    Ok(Cameras::with_usb(head))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_replies_and_rejects_nonsense() {
        assert_eq!(parse_fsm(r#"{"data":802}"#).unwrap(), 802);
        assert!(parse_fsm("").is_err() && parse_fsm(r#"{"data":"x"}"#).is_err());
        assert_eq!(parse_motion(r#"{"form":"0","name":"ai"}"#).unwrap(), "ai");
        let s = parse_services(
            r#"[{"name":"a","protect":0,"status":1},{"name":"b","protect":0,"status":7}]"#,
        )
        .unwrap();
        assert_eq!(
            (s.services[0].running, s.services[1].running),
            (Some(false), None)
        );
    }
}
