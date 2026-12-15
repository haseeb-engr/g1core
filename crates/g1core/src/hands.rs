// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Brings every kind of hand into one form (topic `hands`).
//!
//! g1core reads two kinds itself. For any other, a small program on the robot,
//! an adapter, sends the values. An adapter only reports; it moves nothing.
//!
//! Two-motor hands (Dex2/5): measured on one robot on 15 Dec 2026: open is about 0 rad at the motor; the
//! empty hand closed four times at the same place within 0.2 rad. The robot
//! reports positions only while these motors are switched on.

use crate::contract::{
    AnyHand, Grip, Hand, HandMotor, HandMotors, HandSource, Hands, LinkState, Topic, TwoMotorHand,
};
use crate::store::Store;
use serde::Deserialize;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Places in the robot's motor list, and where each motor stops when the empty
/// hand is closed.
pub const LEFT: [(usize, f32); 2] = [(31, 10.9), (32, 13.5)];
pub const RIGHT: [(usize, f32); 2] = [(33, 12.5), (34, 12.1)];

const OPEN_BELOW: f32 = 0.10;
const CLOSED_ABOVE: f32 = 0.85;
/// The robot closes the hand with 0.3 Nm.
const PUSHING_NM: f32 = 0.2;
const STILL_RAD_S: f32 = 0.5;

pub fn hand(motors: [HandMotor; 2], full: [f32; 2]) -> TwoMotorHand {
    let part = |i: usize| motors[i].position.map(|p| (p / full[i]).clamp(0.0, 1.0));
    let (grip, closed) = match (part(0), part(1)) {
        (Some(a), Some(b)) => {
            let stopped = motors
                .iter()
                .all(|m| m.tau > PUSHING_NM && m.speed.abs() < STILL_RAD_S);
            let grip = if a < OPEN_BELOW && b < OPEN_BELOW && !stopped {
                Grip::Open
            } else if a > CLOSED_ABOVE && b > CLOSED_ABOVE {
                Grip::Closed
            } else if stopped {
                Grip::Blocked
            } else {
                Grip::Between
            };
            (grip, Some(((a + b) * 50.0).round() as u8))
        }
        _ => (Grip::Unknown, None),
    };
    TwoMotorHand {
        grip,
        closed_pct: closed,
        motors: motors.into(),
    }
}

pub const TWO_MOTOR: &str = "two_motor";
pub const DEX3: &str = "dex3";
/// An adapter that is silent for longer no longer counts as current.
const ADAPTER_STALE: Duration = Duration::from_secs(1);
const PERIOD: Duration = Duration::from_millis(100);

/// What an adapter sends.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub kind: String,
    pub closed_pct: Option<u8>,
    /// Worked out from `closed_pct` if absent.
    pub grip: Option<Grip>,
    pub temperature_c: Option<i16>,
    pub fault: Option<String>,
    pub extra: Option<serde_json::Value>,
}

/// Names of kinds appear in alerts and settings, so they stay simple.
pub fn is_kind(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

impl Report {
    fn check(self) -> Result<AnyHand, &'static str> {
        if !is_kind(&self.kind) {
            return Err("kind must be 1 to 32 characters: a-z, 0-9, _ and -");
        }
        if [TWO_MOTOR, DEX3].contains(&self.kind.as_str()) {
            return Err("g1core reads this kind itself; give your adapter another name");
        }
        if self.closed_pct.is_some_and(|p| p > 100) {
            return Err("closed_pct must be between 0 and 100");
        }
        if self
            .temperature_c
            .is_some_and(|t| !(-40..=200).contains(&t))
        {
            return Err("temperature_c must be between -40 and 200");
        }
        if self.fault.as_ref().is_some_and(|f| f.len() > 200) {
            return Err("fault must be at most 200 characters");
        }
        let grip = self.grip.unwrap_or(match self.closed_pct {
            None => Grip::Unknown,
            Some(p) if f32::from(p) < OPEN_BELOW * 100.0 => Grip::Open,
            Some(p) if f32::from(p) > CLOSED_ABOVE * 100.0 => Grip::Closed,
            Some(_) => Grip::Between,
        });
        Ok(AnyHand {
            kind: self.kind,
            source: HandSource::Adapter,
            grip,
            closed_pct: self.closed_pct,
            temperature_c: self.temperature_c,
            fault: self.fault.filter(|f| !f.is_empty()),
            extra: self.extra,
        })
    }
}

fn from_two_motor(h: TwoMotorHand) -> AnyHand {
    AnyHand {
        kind: TWO_MOTOR.into(),
        source: HandSource::BuiltIn,
        grip: h.grip,
        closed_pct: h.closed_pct,
        temperature_c: h.motors.iter().map(|m| m.temperature_c).max(),
        fault: None,
        extra: None,
    }
}

/// Where a Dex3 counts as closed depends on the grasp, so its grip stays
/// unknown; the finger angles are in `hand_left` and `hand_right`.
fn from_dex3(h: &Hand) -> AnyHand {
    AnyHand {
        kind: DEX3.into(),
        source: HandSource::BuiltIn,
        grip: Grip::Unknown,
        closed_pct: None,
        temperature_c: h.temperature_c.iter().copied().max(),
        fault: (h.error != [0, 0])
            .then(|| format!("reports errors {:#x} {:#x}", h.error[0], h.error[1])),
        extra: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    /// "auto", "none" or a kind, per side.
    wanted: [String; 2],
    adapters: Mutex<[Option<(AnyHand, Instant)>; 2]>,
}

#[derive(Debug, Clone)]
pub struct Hub(Arc<Inner>);

impl Default for Hub {
    fn default() -> Self {
        Self::new("auto", "auto")
    }
}

impl Hub {
    pub fn new(left: &str, right: &str) -> Self {
        Self(Arc::new(Inner {
            wanted: [left.into(), right.into()],
            adapters: Mutex::default(),
        }))
    }

    fn wanted(&self, side: Side) -> &str {
        &self.0.wanted[side as usize]
    }

    /// Takes a report from an adapter.
    pub fn report(&self, side: Side, r: Report) -> Result<(), String> {
        let hand = r.check()?;
        let wanted = self.wanted(side);
        if wanted != "auto" && wanted != hand.kind {
            return Err(format!(
                "the settings of this robot say {wanted:?} for the {} hand",
                side.name()
            ));
        }
        let mut a = self
            .0
            .adapters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((old, at)) = &a[side as usize] {
            if old.kind != hand.kind && at.elapsed() < ADAPTER_STALE {
                return Err(format!(
                    "the adapter {:?} already reports the {} hand",
                    old.kind,
                    side.name()
                ));
            }
        }
        a[side as usize] = Some((hand, Instant::now()));
        Ok(())
    }

    fn adapter(&self, side: Side) -> Option<(AnyHand, Instant)> {
        let a = self
            .0
            .adapters
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        a[side as usize].clone()
    }

    fn pick(&self, side: Side, built_in: Vec<AnyHand>) -> Option<AnyHand> {
        let live = self
            .adapter(side)
            .filter(|(_, at)| at.elapsed() < ADAPTER_STALE)
            .map(|(h, _)| h);
        // Somebody set up the adapter on purpose, so it comes first.
        let mut all = live.into_iter().chain(built_in);
        match self.wanted(side) {
            "none" => None,
            "auto" => all.next(),
            kind => all.find(|h| h.kind == kind),
        }
    }

    pub fn now(&self, store: &Store) -> Hands {
        let two = store.get_live::<HandMotors>(Topic::HandMotors);
        let (l, r) = two.map_or((None, None), |t| (Some(t.left), Some(t.right)));
        let side = |side, two: Option<TwoMotorHand>, topic| {
            let dex3 = store.get_live::<Hand>(topic);
            let built_in = dex3.iter().map(from_dex3).chain(two.map(from_two_motor));
            self.pick(side, built_in.collect())
        };
        Hands {
            left: side(Side::Left, l, Topic::HandLeft),
            right: side(Side::Right, r, Topic::HandRight),
        }
    }

    /// What people should know about missing hands: (side, text).
    pub fn problems(&self, now: &Hands) -> Vec<(&'static str, String)> {
        [(Side::Left, &now.left), (Side::Right, &now.right)]
            .into_iter()
            .filter(|(_, hand)| hand.is_none())
            .filter_map(|(side, _)| {
                let name = side.name();
                let text = match (self.wanted(side), self.adapter(side)) {
                    ("none", _) => return None,
                    (_, Some((h, at))) => format!(
                        "The adapter {:?} of the {name} hand stopped sending {} s ago",
                        h.kind,
                        at.elapsed().as_secs()
                    ),
                    ("auto", None) => return None,
                    (kind, None) => {
                        format!(
                            "The settings say {kind:?} for the {name} hand, but it sends no data"
                        )
                    }
                };
                Some((name, text))
            })
            .collect()
    }

    /// Keeps the topic up to date while the robot sends data.
    pub async fn run(self, store: Arc<Store>) {
        let mut tick = tokio::time::interval(PERIOD);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if store.link(Topic::Joints, 0.0).state == LinkState::Live {
                store.publish(Topic::Hands, &self.now(&store));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(a: f32, b: f32, tau: f32, speed: f32) -> TwoMotorHand {
        let m = |p| HandMotor {
            position: Some(p),
            speed,
            tau,
            temperature_c: 40,
            voltage_v: 21.0,
            status: 0,
        };
        hand([m(a), m(b)], LEFT.map(|m| m.1))
    }

    #[test]
    fn reads_what_was_measured_on_the_robot() {
        assert_eq!(at(-0.06, -0.08, -0.3, 0.0).grip, Grip::Open);
        assert_eq!(at(10.85, 13.49, 0.3, 0.0).grip, Grip::Closed);
        let cloth = at(4.11, 5.34, 0.3, 0.0);
        assert_eq!((cloth.grip, cloth.closed_pct), (Grip::Blocked, Some(39)));
        assert_eq!(at(4.6, 6.3, 0.2, 30.0).grip, Grip::Between);
    }

    #[test]
    fn says_nothing_while_the_motors_are_off() {
        let mut off = at(0.0, 0.0, 0.0, 0.0).motors;
        off[0].position = None;
        let off: [HandMotor; 2] = off.try_into().unwrap();
        let h = hand(off, LEFT.map(|m| m.1));
        assert_eq!((h.grip, h.closed_pct), (Grip::Unknown, None));
    }

    fn report(json: &str) -> Report {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn every_kind_ends_in_the_same_form() {
        let (store, hub) = (Store::default(), Hub::default());
        assert_eq!(hub.now(&store), Hands::default());
        let two = at(10.85, 13.49, 0.3, 0.0);
        store.publish(
            Topic::HandMotors,
            &HandMotors {
                left: two.clone(),
                right: two,
            },
        );
        let dex3 = Hand {
            q: vec![0.1; 7],
            temperature_c: vec![30, 41, 35],
            pressure_raw: vec![],
            error: [4, 0],
        };
        store.publish(Topic::HandRight, &dex3);
        let h = hub.now(&store);
        let (l, r) = (h.left.unwrap(), h.right.unwrap());
        assert_eq!(
            (l.kind.as_str(), l.grip, l.temperature_c),
            (TWO_MOTOR, Grip::Closed, Some(40))
        );
        assert_eq!(
            (r.kind.as_str(), r.grip, r.temperature_c),
            (DEX3, Grip::Unknown, Some(41))
        );
        assert!(r.fault.unwrap().contains("0x4"));

        hub.report(Side::Left, report(r#"{"kind":"dex1","closed_pct":5}"#))
            .unwrap();
        let l = hub.now(&store).left.unwrap();
        assert_eq!((l.kind.as_str(), l.grip), ("dex1", Grip::Open));
        let e = hub
            .report(Side::Left, report(r#"{"kind":"other"}"#))
            .unwrap_err();
        assert!(e.contains("already"), "{e}");
    }

    #[test]
    fn a_silent_adapter_is_noticed_and_its_values_go() {
        let (store, hub) = (Store::default(), Hub::new("dex1", "none"));
        assert!(hub.problems(&hub.now(&store))[0]
            .1
            .contains("sends no data"));
        assert!(hub
            .report(Side::Right, report(r#"{"kind":"dex1"}"#))
            .is_err());
        hub.report(Side::Left, report(r#"{"kind":"dex1","closed_pct":90}"#))
            .unwrap();
        assert_eq!(hub.now(&store).left.unwrap().grip, Grip::Closed);
        assert!(hub.problems(&hub.now(&store)).is_empty());
        std::thread::sleep(ADAPTER_STALE + Duration::from_millis(50));
        let now = hub.now(&store);
        assert!(now.left.is_none() && hub.problems(&now)[0].1.contains("stopped"));
    }

    #[test]
    fn refuses_impossible_reports() {
        for bad in [
            r#"{"kind":"Dex 1"}"#,
            r#"{"kind":"dex3"}"#,
            r#"{"kind":"a","closed_pct":101}"#,
            r#"{"kind":"a","temperature_c":999}"#,
        ] {
            assert!(
                Hub::default().report(Side::Left, report(bad)).is_err(),
                "{bad}"
            );
        }
        assert!(serde_json::from_str::<Report>(r#"{"kind":"a","closd_pct":1}"#).is_err());
    }
}
