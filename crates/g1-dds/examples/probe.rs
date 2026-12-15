// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Prints one message per topic, the receive rates and the three query replies.
use g1_dds::{Event, Query, Robot, Topic};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// First message as text, its count, when it came, newest count.
type Seen = (String, u64, Instant, u64);

fn main() {
    let iface = std::env::args().nth(1).unwrap_or_else(|| "eth0".into());
    let seen: Arc<Mutex<BTreeMap<String, Seen>>> = Arc::default();
    let s = seen.clone();
    let r = Robot::open(&iface, move |e, n| {
        let key = match e {
            Event::Low(_) => "low",
            Event::Battery(_) => "battery",
            Event::Board(_) => "board",
            Event::TorsoImu(_) => "torso",
            Event::HandLeft(_) => "hand_left",
            Event::HandRight(_) => "hand_right",
            Event::Odom(_) => "odom",
        };
        s.lock()
            .unwrap()
            .entry(key.into())
            .or_insert_with(|| (format!("{e:?}"), n, Instant::now(), n))
            .3 = n;
    })
    .expect("open");
    for (t, name) in [
        (Topic::Low, "rt/lf/lowstate"),
        (Topic::Battery, "rt/lf/bmsstate"),
        (Topic::Board, "rt/lf/mainboardstate"),
        (Topic::TorsoImu, "rt/lf/secondary_imu"),
        (Topic::HandLeft, "rt/lf/dex3/left/state"),
        (Topic::HandRight, "rt/lf/dex3/right/state"),
        (Topic::Odom, "rt/odommodestate"),
    ] {
        r.subscribe(t, name, 0).expect(name);
    }
    std::thread::sleep(Duration::from_secs(8));
    for (k, (msg, first, t, last)) in seen.lock().unwrap().iter() {
        println!(
            "{k}: {:.1} Hz\n   {msg}",
            (last - first) as f64 / t.elapsed().as_secs_f64()
        );
    }
    for q in [Query::FsmId, Query::Services, Query::MotionMode] {
        println!("{q:?}: {:?}", r.query(q));
    }
    std::process::exit(0);
}
