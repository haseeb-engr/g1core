// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Settings file (TOML). Unknown keys are errors, so a typo never goes unnoticed.

use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Name shown to people. Default: host name.
    pub name: Option<String>,
    pub port: u16,
    pub data_dir: Option<PathBuf>,
    pub limits: Limits,
    pub recorder: Recorder,
    pub network: Network,
    pub update: Update,
    pub hands: HandKinds,
}

/// Who on the network may look at the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Read {
    /// Everybody on that network, without login and unencrypted.
    #[default]
    Open,
    /// Only paired computers, encrypted.
    Paired,
}

/// Access from other computers. Off unless an interface is given.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Network {
    /// For example "wlan0". Never the robot's internal network.
    pub interface: Option<String>,
    pub read: Read,
    /// Also show the camera to everybody when `read` is "open". Off by
    /// default: pictures can show people. Paired computers always may.
    pub camera: bool,
    /// With open reading: also open the encrypted door (port 8743), where
    /// paired computers can do more than look, for example start an update.
    pub also_paired: bool,
    /// Default: 8701 for open reading, 8743 for paired computers.
    pub port: Option<u16>,
}
impl Network {
    pub fn port(&self, read: Read) -> u16 {
        self.port.unwrap_or(match read {
            Read::Open => 8701,
            Read::Paired => 8743,
        })
    }
}

/// Updates of g1core itself. Off unless the folder of the updater is given.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Update {
    /// Where `g1core_update.py` is installed, e.g. "/home/unitree/g1core".
    pub dir: Option<PathBuf>,
}

/// Which hands are attached. Normally found out by itself.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HandKinds {
    /// "auto", "none", "two_motor", "dex3", or the kind an adapter sends.
    pub left: String,
    pub right: String,
}
impl Default for HandKinds {
    fn default() -> Self {
        Self {
            left: "auto".into(),
            right: "auto".into(),
        }
    }
}

/// When to warn. Our own conservative defaults, not limits from the vendor.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub battery_warning_pct: u8,
    pub battery_critical_pct: u8,
    pub motor_warning_c: i16,
    pub motor_critical_c: i16,
    /// Small motors of two-motor hands. They heat up when a hand stays closed.
    pub hand_warning_c: i16,
    pub hand_critical_c: i16,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recorder {
    pub enabled: bool,
    /// Oldest recordings are deleted above this total.
    pub max_total_mb: u64,
    /// Recording pauses when the disk has less free space than this.
    pub min_free_mb: u64,
    /// A new file is started after this time.
    pub minutes_per_file: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            name: None,
            port: 8700,
            data_dir: None,
            limits: Limits::default(),
            recorder: Recorder::default(),
            network: Network::default(),
            update: Update::default(),
            hands: HandKinds::default(),
        }
    }
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            battery_warning_pct: 25,
            battery_critical_pct: 12,
            motor_warning_c: 70,
            motor_critical_c: 85,
            hand_warning_c: 60,
            hand_critical_c: 75,
        }
    }
}
impl Default for Recorder {
    fn default() -> Self {
        Self {
            enabled: true,
            max_total_mb: 2048,
            min_free_mb: 2048,
            minutes_per_file: 10,
        }
    }
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let c: Self = toml::from_str(&text).with_context(|| format!("in {}", path.display()))?;
        c.check()
            .with_context(|| format!("in {}", path.display()))?;
        Ok(c)
    }

    fn check(&self) -> Result<()> {
        let l = &self.limits;
        ensure!(
            l.battery_critical_pct < l.battery_warning_pct,
            "battery_critical_pct must be below battery_warning_pct"
        );
        ensure!(
            l.motor_critical_c > l.motor_warning_c,
            "motor_critical_c must be above motor_warning_c"
        );
        for kind in [&self.hands.left, &self.hands.right] {
            ensure!(
                crate::hands::is_kind(kind),
                "{kind:?} is not a kind of hand; use a-z, 0-9, _ and -"
            );
        }
        ensure!(
            self.recorder.minutes_per_file > 0,
            "minutes_per_file must be at least 1"
        );
        Ok(())
    }

    pub fn data_dir(&self) -> Result<PathBuf> {
        if let Some(d) = &self.data_dir {
            return Ok(d.clone());
        }
        let base = match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(d) => PathBuf::from(d),
            None => {
                PathBuf::from(std::env::var_os("HOME").context("HOME is not set; set data_dir")?)
                    .join(".local/share")
            }
        };
        Ok(base.join("g1core"))
    }
}

/// Identity of this installation: random, created once. An address or host name
/// is never an identity, because every G1 uses the same ones.
pub fn robot_id(data_dir: &Path) -> Result<String> {
    use std::io::{Read, Write};
    let path = data_dir.join("robot_id");
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let id = s.trim().to_owned();
            ensure!(
                id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()),
                "{} is damaged",
                path.display()
            );
            return Ok(id);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    }
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    let mut raw = [0u8; 8];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let mut f =
        std::fs::File::create_new(&path).with_context(|| format!("creating {}", path.display()))?;
    writeln!(f, "{id}")?;
    f.sync_all()?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_typos_and_crossed_limits() {
        assert!(toml::from_str::<Config>("prot = 1").is_err());
        let c: Config = toml::from_str("[limits]\nbattery_warning_pct = 5").unwrap();
        assert!(c.check().is_err());
        assert!(Config::default().check().is_ok());
    }

    #[test]
    fn id_is_stable() {
        let d = tempfile::tempdir().unwrap();
        let a = robot_id(d.path()).unwrap();
        assert_eq!(a, robot_id(d.path()).unwrap());
        std::fs::write(d.path().join("robot_id"), "x").unwrap();
        assert!(robot_id(d.path()).is_err());
    }
}
