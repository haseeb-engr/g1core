// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Shows that a new version exists and starts the updater.
//!
//! This program neither downloads nor installs anything. A separate one
//! (`update/g1core_update.py`) does, and checks signature and version itself,
//! so nothing that arrives here has to be trusted.

use anyhow::{ensure, Context, Result};
use axum::body::Body;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const MAX_UPLOAD: u64 = 100_000_000;
const UPLOAD_TIME: Duration = Duration::from_secs(600);

#[derive(Debug)]
struct Inner {
    /// Where the updater keeps its files.
    dir: PathBuf,
    /// Starts the updater and returns at once.
    start: Vec<String>,
    /// Encrypted door where paired computers can press the button.
    login_port: Option<u16>,
    uploading: tokio::sync::Mutex<()>,
}

/// The default cannot update.
#[derive(Debug, Clone, Default)]
pub struct Handle(Option<Arc<Inner>>);

impl Handle {
    pub fn new(dir: PathBuf, start: Vec<String>, login_port: Option<u16>) -> Self {
        Self(Some(Arc::new(Inner {
            dir,
            start,
            login_port,
            uploading: tokio::sync::Mutex::default(),
        })))
    }

    /// What the updater last reported.
    pub async fn status(&self, may_start: bool) -> Value {
        let current = env!("CARGO_PKG_VERSION");
        let Some(i) = &self.0 else {
            return json!({"current": current, "possible": false});
        };
        let file = tokio::fs::read(i.dir.join("update-status.json")).await;
        let s: Value = file
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let new = s["available"]["version"]
            .as_str()
            .is_some_and(|v| v != current);
        json!({
            "current": current,
            "possible": true,
            "may_start": may_start,
            "login_port": i.login_port,
            "available": if new { s["available"].clone() } else { Value::Null },
            "state": s["state"],
            "message": s["message"],
            "checked_s": s["checked_s"],
        })
    }

    pub async fn start(&self) -> Result<()> {
        let i = self.0.as_ref().context("updates are not set up")?;
        let (program, args) = i.start.split_first().context("no updater")?;
        let run = tokio::process::Command::new(program).args(args).output();
        let out = tokio::time::timeout(Duration::from_secs(10), run).await??;
        ensure!(out.status.success(), "the updater could not be started");
        Ok(())
    }

    /// Takes a release file from the browser, for robots without internet.
    pub async fn upload(&self, body: Body) -> Result<()> {
        let i = self.0.as_ref().context("updates are not set up")?;
        let _one = i
            .uploading
            .try_lock()
            .context("somebody else is sending a file")?;
        let part = i.dir.join("update-upload.part");
        let receive = async {
            let mut f = tokio::fs::File::create(&part).await?;
            let mut size = 0;
            let mut s = body.into_data_stream();
            while let Some(chunk) = s.next().await {
                let chunk = chunk.context("the file did not arrive completely")?;
                size += chunk.len() as u64;
                ensure!(size <= MAX_UPLOAD, "the file is too large");
                f.write_all(&chunk).await?;
            }
            ensure!(size > 0, "the file is empty");
            f.sync_all().await?;
            Ok(())
        };
        let got = tokio::time::timeout(UPLOAD_TIME, receive)
            .await
            .context("the file took too long")
            .and_then(|r| r);
        if got.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
            return got;
        }
        tokio::fs::rename(&part, i.dir.join("update-upload.tar")).await?;
        self.start().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn offers_only_other_versions_and_takes_whole_files() {
        let d = tempfile::tempdir().unwrap();
        let h = Handle::new(d.path().into(), vec!["true".into()], Some(8743));
        let offer = |v: &str| {
            let s = json!({"available": {"version": v, "notes": ""}});
            std::fs::write(d.path().join("update-status.json"), s.to_string()).unwrap();
        };
        assert!(h.status(false).await["available"].is_null());
        offer("99.0.0");
        assert_eq!(h.status(false).await["available"]["version"], "99.0.0");
        offer(env!("CARGO_PKG_VERSION"));
        assert!(h.status(false).await["available"].is_null());

        assert!(h.upload(Body::from("data")).await.is_ok());
        assert!(h.upload(Body::empty()).await.is_err());
        assert!(d.path().join("update-upload.tar").exists());
        let h = Handle::new(d.path().into(), vec!["false".into()], None);
        assert!(h.start().await.is_err());
        assert!(Handle::default().start().await.is_err());
    }
}
