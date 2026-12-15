// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Holds the latest sample of every topic. Writers never wait for readers:
//! a slow reader simply finds a newer value when it comes back.

use crate::contract::{Link, LinkState, Topic};
use serde::Serialize;
use serde_json::value::RawValue;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

#[derive(Debug)]
pub struct Sample {
    pub topic: Topic,
    /// Counts up by one per sample of this topic, starting at 1.
    pub seq: u64,
    /// Agent wall clock when the sample arrived. May jump; use `at` for ages.
    pub t_ns: u64,
    pub at: Instant,
    pub data: Box<RawValue>,
}

impl Sample {
    pub fn age(&self) -> Duration {
        self.at.elapsed()
    }

    /// Whether the value may still be presented as current.
    pub fn is_fresh(&self) -> bool {
        self.age() <= Duration::from_millis(self.topic.stale_after_ms())
    }
}

type Slot = watch::Sender<Option<Arc<Sample>>>;

#[derive(Debug)]
pub struct Store {
    started: Instant,
    slots: Vec<Slot>,
    tap: OnceLock<mpsc::SyncSender<Arc<Sample>>>,
    tap_dropped: AtomicU64,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            slots: Topic::ALL.iter().map(|_| watch::channel(None).0).collect(),
            tap: OnceLock::new(),
            tap_dropped: AtomicU64::new(0),
        }
    }
}

impl Store {
    /// Steady clock in ms since the agent started, for measuring delays.
    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The message sent to clients. `age_ms` and `fresh` hold at `sent_ms`;
    /// a client adds the time the message spent on its way.
    pub fn envelope(&self, topic: Topic) -> String {
        let name = topic.name();
        let sent = self.now_ms();
        match self.latest(topic) {
            Some(s) => format!(
                r#"{{"topic":"{name}","seq":{},"t_ns":{},"sent_ms":{sent},"age_ms":{},"fresh":{},"data":{}}}"#,
                s.seq,
                s.t_ns,
                s.age().as_millis(),
                s.is_fresh(),
                s.data.get()
            ),
            None => format!(
                r#"{{"topic":"{name}","seq":0,"t_ns":null,"sent_ms":{sent},"age_ms":null,"fresh":false,"data":null}}"#
            ),
        }
    }

    fn slot(&self, topic: Topic) -> &Slot {
        &self.slots[topic as usize]
    }

    pub fn publish<T: Serialize>(&self, topic: Topic, value: &T) {
        match serde_json::value::to_raw_value(value) {
            Ok(data) => self.publish_raw(topic, data),
            Err(e) => tracing::error!("cannot encode {}: {e}", topic.name()),
        }
    }

    pub fn publish_raw(&self, topic: Topic, data: Box<RawValue>) {
        let t_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        let at = Instant::now();
        let mut data = Some(data);
        let mut sample = None;
        self.slot(topic).send_modify(|slot| {
            let seq = slot.as_ref().map_or(1, |s| s.seq + 1);
            if let Some(data) = data.take() {
                let s = Arc::new(Sample {
                    topic,
                    seq,
                    t_ns,
                    at,
                    data,
                });
                sample = Some(s.clone());
                *slot = Some(s);
            }
        });
        if let (Some(tap), Some(s)) = (self.tap.get(), sample) {
            if tap.try_send(s).is_err() {
                self.tap_dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn latest(&self, topic: Topic) -> Option<Arc<Sample>> {
        self.slot(topic).borrow().clone()
    }

    pub fn get<T: serde::de::DeserializeOwned>(&self, topic: Topic) -> Option<T> {
        serde_json::from_str(self.latest(topic)?.data.get()).ok()
    }

    /// Like `get`, but only while the value may still be presented as current.
    pub fn get_live<T: serde::de::DeserializeOwned>(&self, topic: Topic) -> Option<T> {
        (self.link(topic, 0.0).state == LinkState::Live).then(|| self.get(topic))?
    }

    pub fn watch(&self, topic: Topic) -> watch::Receiver<Option<Arc<Sample>>> {
        self.slot(topic).subscribe()
    }

    pub fn link(&self, topic: Topic, hz: f32) -> Link {
        match self.latest(topic) {
            None => Link {
                state: LinkState::Never,
                age_ms: None,
                hz: 0.0,
            },
            Some(s) => {
                let age = u64::try_from(s.age().as_millis()).unwrap_or(u64::MAX);
                let state = if s.is_fresh() {
                    LinkState::Live
                } else {
                    LinkState::Stale
                };
                Link {
                    state,
                    age_ms: Some(age),
                    hz,
                }
            }
        }
    }

    /// Connects the recorder. Samples are dropped, and counted, if it falls behind.
    pub fn set_tap(&self, tx: mpsc::SyncSender<Arc<Sample>>) {
        let _ = self.tap.set(tx);
    }

    pub fn tap_dropped(&self) -> u64 {
        self.tap_dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_up_and_keeps_only_the_latest() {
        let s = Store::default();
        assert!(s.latest(Topic::Odom).is_none());
        s.publish(Topic::Odom, &1);
        s.publish(Topic::Odom, &2);
        let l = s.latest(Topic::Odom).unwrap();
        assert_eq!((l.seq, l.data.get()), (2, "2"));
        assert!(s.latest(Topic::Joints).is_none());
    }

    #[test]
    fn full_recorder_never_blocks() {
        let s = Store::default();
        let (tx, _rx) = mpsc::sync_channel(1);
        s.set_tap(tx);
        for i in 0..10 {
            s.publish(Topic::Odom, &i);
        }
        assert_eq!(s.tap_dropped(), 9);
        assert_eq!(s.latest(Topic::Odom).unwrap().seq, 10);
    }

    #[test]
    fn envelope_is_valid_json() {
        let s = Store::default();
        s.publish(Topic::Odom, &serde_json::json!({"a": 1}));
        let v: serde_json::Value = serde_json::from_str(&s.envelope(Topic::Odom)).unwrap();
        assert_eq!(v["fresh"], true);
        let none: serde_json::Value = serde_json::from_str(&s.envelope(Topic::Imu)).unwrap();
        assert_eq!((&none["fresh"], &none["data"]), (&false.into(), &().into()));
        assert_eq!((&v["topic"], &v["data"]["a"]), (&"odom".into(), &1.into()));
    }
}
