// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Plays a recording in a loop at its original speed.

use crate::contract::Topic;
use crate::store::Store;
use anyhow::{ensure, Context, Result};
use serde_json::value::RawValue;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Gaps longer than this (clock changes, pauses) are shortened.
const MAX_GAP: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub struct Step {
    pub wait: Duration,
    pub topic: Topic,
    pub data: Box<RawValue>,
}

/// Reads a file that may come from somebody else: everything is checked
/// against the contract, and unknown topics are skipped.
pub fn load(path: &Path) -> Result<Vec<Step>> {
    let buf = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let stream =
        mcap::MessageStream::new_with_options(&buf, mcap::read::Options::IgnoreEndMagic.into())
            .with_context(|| format!("{} is not an MCAP file", path.display()))?;
    let (mut steps, mut last, mut invalid) = (Vec::new(), None, 0);
    for m in stream {
        let m = match m {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!("recording ends early: {e}");
                break;
            }
        };
        // Health describes the program that recorded, not this one.
        let Some(topic) = Topic::from_name(&m.channel.topic).filter(|t| *t != Topic::Health) else {
            continue;
        };
        let Ok(data) = topic.validate(&m.data) else {
            invalid += 1;
            continue;
        };
        let wait = last.map_or(0, |l| m.log_time.saturating_sub(l));
        last = Some(m.log_time);
        steps.push(Step {
            wait: Duration::from_nanos(wait).min(MAX_GAP),
            topic,
            data,
        });
    }
    if invalid > 0 {
        tracing::warn!("{invalid} messages did not match the contract and were skipped");
    }
    ensure!(
        !steps.is_empty(),
        "{} contains no usable robot data",
        path.display()
    );
    Ok(steps)
}

pub async fn run(store: Arc<Store>, steps: Vec<Step>) {
    loop {
        for s in &steps {
            if !s.wait.is_zero() {
                tokio::time::sleep(s.wait).await;
            }
            store.publish_raw(s.topic, s.data.clone());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_garbage() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x");
        std::fs::write(&p, b"not a recording").unwrap();
        assert!(load(&p).is_err());
        assert!(load(&d.path().join("missing")).is_err());
    }
}
