// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
//! Command line client. Uses only the public API.
#![forbid(unsafe_code)]

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use g1core::contract::{Battery, Health, Level, Mode, Motors, JOINT_NAMES};
use serde_json::Value;
use std::io::Write as _;
use std::process::ExitCode;
use std::time::Duration;

/// Like the standard one, but ends quietly when nobody reads on, as in
/// `g1ctl status | head -1`.
macro_rules! println {
    ($($t:tt)*) => {
        if writeln!(std::io::stdout(), $($t)*).is_err() {
            std::process::exit(0)
        }
    };
}

/// Shows the state of a robot watched by g1core.
#[derive(Debug, Parser)]
#[command(version)]
struct Args {
    /// Address of the g1core program
    #[arg(long, global = true, default_value = "http://127.0.0.1:8700")]
    url: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Summary. Exit code: 0 ok, 1 warning, 2 critical, 3 unknown or not reachable
    Status,
    /// List all topics
    Topics,
    /// Print the latest value of a topic as JSON
    Get { topic: String },
}

struct Client {
    agent: ureq::Agent,
    url: String,
}

impl Client {
    fn get(&self, path: &str) -> Result<Value> {
        let url = format!("{}{path}", self.url.trim_end_matches('/'));
        let mut r = self
            .agent
            .get(&url)
            .call()
            .with_context(|| format!("no answer from {}", self.url))?;
        let status = r.status();
        let v: Value =
            serde_json::from_str(&r.body_mut().read_to_string()?).context("unexpected answer")?;
        if !status.is_success() {
            bail!("{}", v["message"].as_str().unwrap_or("request refused"));
        }
        Ok(v)
    }

    /// The value, unless the robot has stopped sending it.
    fn live<T: serde::de::DeserializeOwned>(&self, h: &Health, topic: &str) -> Result<Option<T>> {
        use g1core::contract::LinkState;
        if h.topics
            .get(topic)
            .is_none_or(|l| l.state != LinkState::Live)
        {
            return Ok(None);
        }
        Ok(serde_json::from_value(
            self.get(&format!("/v1/topics/{topic}"))?["data"].take(),
        )?)
    }
}

fn status(c: &Client) -> Result<Level> {
    let info = c.get("/v1/info")?;
    println!(
        "{} ({}, {})",
        info["name"].as_str().unwrap_or("?"),
        info["source"].as_str().unwrap_or("?"),
        info["id"].as_str().unwrap_or("?")
    );
    let mut m = c.get("/v1/topics/health")?;
    if m["fresh"] == false && !m["data"].is_null() {
        bail!("g1core has stopped updating its state");
    }
    let Some(h): Option<Health> = serde_json::from_value(m["data"].take())? else {
        bail!("g1core has only just started; try again in a second");
    };
    match c.live::<Mode>(&h, "mode")? {
        Some(Mode {
            fsm_id: Some(id),
            fsm_name,
            ..
        }) => println!("Mode     {} ({id})", fsm_name.unwrap_or_default()),
        _ => println!("Mode     unknown"),
    }
    match c.live::<Battery>(&h, "battery")? {
        Some(b) => println!(
            "Battery  {}%  {:.1} V  {:.1} A",
            b.charge_pct, b.voltage_v, b.current_a
        ),
        None => println!("Battery  unknown"),
    }
    let motors = c.live::<Motors>(&h, "motors")?;
    match motors.and_then(|m| {
        m.temperature_c
            .into_iter()
            .zip(JOINT_NAMES)
            .filter_map(|(t, n)| Some((t?, n)))
            .max()
    }) {
        Some((t, name)) => println!("Hottest  {t} °C  {name}"),
        None => println!("Hottest  unknown"),
    }
    for a in &h.alerts {
        let tag = match a.level {
            Level::Critical => "CRITICAL",
            Level::Warning => "WARNING ",
            _ => "WAITING ",
        };
        println!("{tag} {}", a.text);
    }
    if h.alerts.is_empty() {
        println!("No alerts");
    }
    Ok(h.level)
}

fn run(args: Args) -> Result<u8> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .into();
    let c = Client {
        agent,
        url: args.url,
    };
    match args.command {
        Command::Status => {
            return Ok(match status(&c)? {
                Level::Ok => 0,
                Level::Warning => 1,
                Level::Critical => 2,
                Level::Unknown => 3,
            })
        }
        Command::Topics => {
            for t in c.get("/v1/topics")?.as_array().into_iter().flatten() {
                println!(
                    "{:<12} {}",
                    t["name"].as_str().unwrap_or("?"),
                    t["description"].as_str().unwrap_or("")
                );
            }
        }
        Command::Get { topic } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&c.get(&format!("/v1/topics/{topic}"))?)?
            );
        }
    }
    Ok(0)
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("g1ctl: {e:#}");
            ExitCode::from(3)
        }
    }
}
