// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Turns the current state into alerts. Pure logic, plus a loop that runs it.

use crate::config::Limits;
use crate::contract::{
    AgentUsage, Alert, Battery, Grip, Hands, Health, Level, Link, LinkState, Mode, Motors, Topic,
    JOINT_NAMES,
};
use crate::hands::Hub;
use crate::recorder;
use crate::store::Store;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Topics without which the robot cannot be called monitored.
const ESSENTIAL: [Topic; 5] = [
    Topic::Joints,
    Topic::Motors,
    Topic::Imu,
    Topic::Battery,
    Topic::Mode,
];
const START_GRACE: Duration = Duration::from_secs(5);

type Finding = (String, Level, String);

fn data_findings(links: &BTreeMap<String, Link>, uptime: Duration) -> Vec<Finding> {
    let mut out = Vec::new();
    for &t in Topic::ALL {
        if t == Topic::Health {
            continue;
        }
        let Some(link) = links.get(t.name()) else {
            continue;
        };
        let essential = ESSENTIAL.contains(&t);
        match link.state {
            LinkState::Live => {}
            LinkState::Never if essential && uptime > START_GRACE => out.push((
                format!("no_data/{}", t.name()),
                Level::Critical,
                format!("No {} data from the robot", t.name()),
            )),
            LinkState::Never if essential => out.push((
                format!("no_data/{}", t.name()),
                Level::Unknown,
                format!("Waiting for {} data", t.name()),
            )),
            LinkState::Never => {}
            LinkState::Stale => out.push((
                format!("stale/{}", t.name()),
                if essential {
                    Level::Critical
                } else {
                    Level::Warning
                },
                format!(
                    "{} data stopped {} s ago",
                    t.name(),
                    link.age_ms.unwrap_or(0) / 1000
                ),
            )),
        }
    }
    out
}

fn battery_findings(b: &Battery, l: &Limits) -> Vec<Finding> {
    let level = if b.charge_pct <= l.battery_critical_pct {
        Level::Critical
    } else if b.charge_pct <= l.battery_warning_pct {
        Level::Warning
    } else {
        return vec![];
    };
    vec![(
        "battery_low".into(),
        level,
        format!("Battery at {}%", b.charge_pct),
    )]
}

fn motor_findings(m: &Motors, l: &Limits) -> Vec<Finding> {
    let mut out = Vec::new();
    for (i, name) in JOINT_NAMES.iter().enumerate() {
        if let Some(Some(c)) = m.temperature_c.get(i) {
            let level = if *c >= l.motor_critical_c {
                Level::Critical
            } else if *c >= l.motor_warning_c {
                Level::Warning
            } else {
                Level::Ok
            };
            if level > Level::Ok {
                out.push((
                    format!("motor_hot/{name}"),
                    level,
                    format!("Motor {} at {c} °C", name.replace('_', " ")),
                ));
            }
        }
        if let Some(Some(s)) = m.status.get(i) {
            if *s != 0 {
                out.push((
                    format!("motor_status/{name}"),
                    Level::Warning,
                    format!("Motor {} reports status {s:#x}", name.replace('_', " ")),
                ));
            }
        }
    }
    out
}

fn mode_findings(m: &Mode) -> Vec<Finding> {
    match &m.error {
        Some(e) => vec![(
            "mode_unknown".into(),
            Level::Warning,
            format!("Cannot read the control mode: {e}"),
        )],
        None => vec![],
    }
}

fn hand_findings(hub: &Hub, hands: &Hands, l: &Limits) -> Vec<Finding> {
    let mut out: Vec<Finding> = hub
        .problems(hands)
        .into_iter()
        .map(|(side, text)| (format!("hand_silent/{side}"), Level::Warning, text))
        .collect();
    for (side, hand) in [("left", &hands.left), ("right", &hands.right)] {
        let Some(hand) = hand else { continue };
        if let Some(c) = hand.temperature_c.filter(|c| *c >= l.hand_warning_c) {
            let level = if c >= l.hand_critical_c {
                Level::Critical
            } else {
                Level::Warning
            };
            let advice = match hand.grip {
                Grip::Open => "let it cool",
                _ => "open it to let it cool",
            };
            let text = format!("The {side} hand is at {c} °C; {advice}");
            out.push((format!("hand_hot/{side}"), level, text));
        }
        if let Some(f) = &hand.fault {
            let text = format!("The {side} hand ({}): {f}", hand.kind);
            out.push((format!("hand_error/{side}"), Level::Warning, text));
        }
    }
    out
}

fn findings(
    store: &Store,
    links: &BTreeMap<String, Link>,
    limits: &Limits,
    uptime: Duration,
) -> Vec<Finding> {
    let mut out = data_findings(links, uptime);
    if let Some(b) = store.get_live(Topic::Battery) {
        out.extend(battery_findings(&b, limits));
    }
    if let Some(m) = store.get_live(Topic::Motors) {
        out.extend(motor_findings(&m, limits));
    }
    if let Some(m) = store.get_live(Topic::Mode) {
        out.extend(mode_findings(&m));
    }
    out
}

/// Remembers when each alert began. Worst alerts come first.
#[derive(Debug, Default)]
struct Book(HashMap<String, Instant>);

impl Book {
    fn update(&mut self, findings: Vec<Finding>, now: Instant) -> Vec<Alert> {
        self.0.retain(|id, _| findings.iter().any(|f| &f.0 == id));
        let mut alerts: Vec<Alert> = findings
            .into_iter()
            .map(|(id, level, text)| {
                let since = *self.0.entry(id.clone()).or_insert(now);
                Alert {
                    id,
                    level,
                    text,
                    for_s: (now - since).as_secs(),
                }
            })
            .collect();
        alerts.sort_by(|a, b| b.level.cmp(&a.level).then_with(|| a.id.cmp(&b.id)));
        alerts
    }
}

/// (processor seconds, resident MB) of this process.
fn process_usage() -> Option<(f64, f64)> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let f: Vec<&str> = stat.rsplit(')').next()?.split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<f64>().ok();
    let tick = rustix::param::clock_ticks_per_second() as f64;
    Some((
        (n(11)? + n(12)?) / tick,
        n(21)? * rustix::param::page_size() as f64 / 1e6,
    ))
}

pub async fn run(
    store: Arc<Store>,
    limits: Limits,
    recorder: recorder::Handle,
    clients: Arc<AtomicUsize>,
    network: crate::net::Note,
    hands: Hub,
) {
    let start = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut book = Book::default();
    let mut last_seq: HashMap<Topic, u64> = HashMap::new();
    let mut last = (Instant::now(), process_usage());
    loop {
        tick.tick().await;
        let now = Instant::now();
        let dt = (now - last.0).as_secs_f64().max(1e-3);
        let usage = process_usage();
        let cpu = match (last.1, usage) {
            (Some(a), Some(b)) => (b.0 - a.0) / dt * 100.0,
            _ => 0.0,
        };
        last = (now, usage);

        let links: BTreeMap<String, Link> = Topic::ALL
            .iter()
            .filter(|t| **t != Topic::Health)
            .map(|&t| {
                let seq = store.latest(t).map_or(0, |s| s.seq);
                let before = last_seq.insert(t, seq).unwrap_or(seq);
                let hz = (seq - before) as f64 / dt;
                (
                    t.name().to_owned(),
                    store.link(t, (hz * 10.0).round() as f32 / 10.0),
                )
            })
            .collect();
        let mut found = findings(&store, &links, &limits, start.elapsed());
        if let Some(h) = store.get_live(Topic::Hands) {
            found.extend(hand_findings(&hands, &h, &limits));
        }
        let recorder = recorder.status(store.tap_dropped());
        if let Some(note) = recorder.note.as_ref().filter(|_| !recorder.recording) {
            found.push((
                "not_recording".into(),
                Level::Warning,
                format!("Not recording: {note}"),
            ));
        }
        let problem = network.lock().map_or(None, |n| n.clone());
        if let Some(p) = problem {
            found.push((
                "no_network_access".into(),
                Level::Warning,
                format!("Other computers cannot connect: {p}"),
            ));
        }
        let alerts = book.update(found, now);
        let health = Health {
            level: alerts.iter().map(|a| a.level).max().unwrap_or(Level::Ok),
            alerts,
            topics: links,
            agent: AgentUsage {
                cpu_pct: (cpu * 10.0).round() as f32 / 10.0,
                memory_mb: usage.map_or(0.0, |u| (u.1 * 10.0).round() as f32 / 10.0),
                clients: clients.load(Ordering::Relaxed),
            },
            recorder,
        };
        store.publish(Topic::Health, &health);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn battery(pct: u8) -> Battery {
        Battery {
            charge_pct: pct,
            health_pct: 100,
            cycles: 1,
            voltage_v: 50.0,
            current_a: -1.0,
            cells_v: vec![],
            temperature_c: vec![],
        }
    }
    fn link(state: LinkState) -> Link {
        Link {
            state,
            age_ms: Some(9000),
            hz: 0.0,
        }
    }

    #[test]
    fn a_hot_or_faulty_hand_of_any_kind_is_reported() {
        let hand = |c, fault: Option<&str>| {
            Some(crate::contract::AnyHand {
                kind: "dex1".into(),
                source: crate::contract::HandSource::Adapter,
                grip: Grip::Closed,
                closed_pct: Some(100),
                temperature_c: Some(c),
                fault: fault.map(Into::into),
                extra: None,
            })
        };
        let both = |left, right| Hands { left, right };
        let (l, hub) = (Limits::default(), Hub::default());
        assert!(hand_findings(&hub, &both(hand(45, None), hand(59, None)), &l).is_empty());
        let f = hand_findings(&hub, &both(hand(60, None), hand(75, None)), &l);
        assert_eq!((f[0].1, f[1].1), (Level::Warning, Level::Critical));
        let f = hand_findings(&hub, &both(None, hand(30, Some("cable"))), &l);
        assert!(f.len() == 1 && f[0].2.contains("cable"));
    }

    #[test]
    fn battery_levels() {
        let l = Limits::default();
        assert!(battery_findings(&battery(26), &l).is_empty());
        assert_eq!(battery_findings(&battery(25), &l)[0].1, Level::Warning);
        assert_eq!(battery_findings(&battery(12), &l)[0].1, Level::Critical);
        assert_eq!(battery_findings(&battery(0), &l)[0].1, Level::Critical);
    }

    #[test]
    fn hot_motor_and_status() {
        let mut m = Motors {
            temperature_c: vec![Some(40); 29],
            voltage_v: vec![None; 29],
            status: vec![Some(0); 29],
        };
        assert!(motor_findings(&m, &Limits::default()).is_empty());
        m.temperature_c[3] = Some(90);
        m.temperature_c[4] = None;
        m.status[0] = Some(2);
        let f = motor_findings(&m, &Limits::default());
        assert_eq!(f.len(), 2);
        assert_eq!(
            f[1],
            (
                "motor_hot/left_knee".into(),
                Level::Critical,
                "Motor left knee at 90 °C".into()
            )
        );
    }

    #[test]
    fn missing_data_is_critical_only_when_essential_and_after_the_grace_time() {
        let links: BTreeMap<_, _> = Topic::ALL
            .iter()
            .map(|t| (t.name().to_owned(), link(LinkState::Never)))
            .collect();
        let f = data_findings(&links, Duration::from_secs(1));
        assert_eq!(
            f.len(),
            ESSENTIAL.len(),
            "must not look healthy while starting"
        );
        assert!(f.iter().all(|x| x.1 == Level::Unknown));
        let f = data_findings(&links, Duration::from_secs(10));
        assert_eq!(f.len(), ESSENTIAL.len());
        assert!(f.iter().all(|x| x.1 == Level::Critical));
    }

    #[test]
    fn stale_data_raises_no_alert_from_its_old_value() {
        // An old "battery full" must not hide the problem, nor an old "low" persist.
        let links = BTreeMap::from([("battery".to_owned(), link(LinkState::Stale))]);
        let f = data_findings(&links, Duration::from_secs(10));
        assert_eq!(f[0].0, "stale/battery");
        assert_eq!(f[0].1, Level::Critical);
    }

    #[test]
    fn alerts_keep_their_start_time_and_sort_by_severity() {
        let mut b = Book::default();
        let t0 = Instant::now();
        let w = ("a".to_owned(), Level::Warning, String::new());
        b.update(vec![w.clone()], t0);
        let c = ("b".to_owned(), Level::Critical, String::new());
        let a = b.update(vec![w.clone(), c], t0 + Duration::from_secs(5));
        assert_eq!((a[0].id.as_str(), a[0].for_s, a[1].for_s), ("b", 0, 5));
        b.update(vec![], t0 + Duration::from_secs(6));
        let a = b.update(vec![w], t0 + Duration::from_secs(9));
        assert_eq!(a[0].for_s, 0);
    }
}
