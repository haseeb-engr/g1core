// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
#![forbid(unsafe_code)]

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use g1core::access::{Access, CODE_MINUTES};
use g1core::{api, camera, config, health, net, recorder, source, store::Store, update};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

/// Monitors a Unitree G1. Cannot move it.
///
/// Without options it shows a simulated robot. It answers only on this
/// computer unless --network is given. Then everybody on that network can look
/// at the data. With "--read paired" only computers you have paired can.
#[derive(Debug, Parser)]
#[command(version, verbatim_doc_comment, after_help = concat!("Developed by ", env!("CARGO_PKG_AUTHORS"), ", Fraunhofer IOSB-INA"))]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    /// Read the real robot through this network interface, usually eth0 (run on the robot's computer)
    #[arg(long, value_name = "INTERFACE", conflicts_with_all = ["replay", "fault"])]
    robot: Option<String>,
    /// Play a recording in a loop
    #[arg(long, value_name = "FILE", conflicts_with = "fault")]
    replay: Option<PathBuf>,
    /// Give the simulated robot a problem
    #[arg(long, value_enum)]
    fault: Option<source::sim::Fault>,
    /// Let other computers look at the data through this interface, e.g. wlan0
    #[arg(long, value_name = "INTERFACE")]
    network: Option<String>,
    /// Who may look: everybody on that network, or only paired computers (default open)
    #[arg(long, value_enum)]
    read: Option<config::Read>,
    /// Settings file
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Port on this computer (default 8700)
    #[arg(long)]
    port: Option<u16>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a one-time code that gives a person access over the network
    Pair {
        /// Who gets access, e.g. "Anna, laptop"
        name: String,
        /// How long the access lasts
        #[arg(long, default_value_t = 180)]
        days: u64,
    },
    /// List who has access
    Clients,
    /// Withdraw somebody's access
    Revoke {
        /// Shown by "g1core clients"
        id: String,
    },
}

fn manage(command: Command, cfg: &config::Config) -> Result<()> {
    let dir = cfg.data_dir()?;
    let access = Access::new(&dir);
    let date = |s: u64| {
        jiff::Timestamp::from_second(i64::try_from(s).unwrap_or(i64::MAX))
            .map_or_else(|_| "?".into(), |t| t.strftime("%Y-%m-%d").to_string())
    };
    match command {
        Command::Pair { name, days } => {
            let place = net::Place::load(&dir)?;
            let Some(fingerprint) = &place.fingerprint else {
                println!("No pairing needed: everybody on the network may look. Open:");
                for a in place.addresses() {
                    println!("  http://{a}:{}", place.port);
                }
                println!("To allow only paired computers, start g1core with --read paired.");
                return Ok(());
            };
            let addresses = place.addresses();
            anyhow::ensure!(
                !addresses.is_empty(),
                "{} has no network address at the moment",
                place.interface
            );
            let code = access.create_code(&name, days)?;
            println!("Access for {name:?}. Works once, within {CODE_MINUTES} minutes.\n");
            println!("In a browser:");
            for a in &addresses {
                println!("  1. Open https://{a}:{}", place.port);
            }
            println!("  2. The browser warns about the certificate. Open its details and compare");
            println!("     the SHA-256 fingerprint. Only go on if it is exactly this one:");
            let f = fingerprint.to_uppercase();
            let pairs: Vec<&str> = (0..f.len())
                .step_by(2)
                .filter_map(|i| f.get(i..i + 2))
                .collect();
            for line in pairs.chunks(16) {
                println!("       {}", line.join(":"));
            }
            println!("  3. Enter the code {code}\n");
            println!("In Python (checks the fingerprint by itself):");
            for a in addresses {
                println!(
                    "  python3 -m g1core pair \"g1core://{a}:{}/?code={code}&cert={}\"",
                    place.port, fingerprint
                );
            }
            println!("\nGive this only to that person, not through a public channel.");
        }
        Command::Clients => {
            let list = access.list()?;
            if list.is_empty() {
                println!("Nobody has access over the network.");
            }
            for c in list {
                println!(
                    "{}  {}  until {}  {}",
                    c.id,
                    date(c.created_s),
                    date(c.expires_s),
                    c.name
                );
            }
        }
        Command::Revoke { id } => match access.revoke(&id)? {
            Some(c) => println!(
                "{} no longer has access. Open connections end within seconds.",
                c.name
            ),
            None => anyhow::bail!("there is no client {id:?}; see: g1core clients"),
        },
    }
    Ok(())
}

fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map_or_else(|_| "G1".into(), |s| s.trim().to_owned())
}

#[cfg(feature = "sdk")]
fn open_robot(store: &Arc<Store>, iface: &str) -> Result<camera::Handle> {
    source::robot::start(store, iface)
}
#[cfg(not(feature = "sdk"))]
fn open_robot(_: &Arc<Store>, _: &str) -> Result<camera::Handle> {
    anyhow::bail!("this build has no robot support; build it with --features sdk")
}

async fn stop_signal() -> Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    tokio::select! {
        _ = term.recv() => {}
        r = tokio::signal::ctrl_c() => r?,
    }
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
    let cfg = config::Config::load(args.config.as_deref())?;
    if let Some(command) = args.command {
        return manage(command, &cfg);
    }
    let port = args.port.unwrap_or(cfg.port);
    let network = args
        .network
        .clone()
        .or_else(|| cfg.network.interface.clone());

    // Take the port first, so that a second copy stops before touching anything.
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("port {port} is not available; is g1core already running?"))?;

    let store = Arc::new(Store::default());
    let data_dir = cfg.data_dir()?;
    let (kind, id, name) = if args.robot.is_some() {
        (
            "robot",
            config::robot_id(&data_dir)?,
            cfg.name.clone().unwrap_or_else(host_name),
        )
    } else if args.replay.is_some() {
        ("replay", "replay".into(), "Recording".into())
    } else {
        ("simulation", "simulation".into(), "Simulated G1".into())
    };

    // Only real data is worth keeping.
    let (rec, rec_guard) = if args.robot.is_some() && cfg.recorder.enabled {
        let info = BTreeMap::from([
            ("robot_id".to_owned(), id.clone()),
            ("robot_name".to_owned(), name.clone()),
            (
                "g1core_version".to_owned(),
                env!("CARGO_PKG_VERSION").to_owned(),
            ),
        ]);
        let dir = data_dir.join("recordings");
        match recorder::start(&store, dir, cfg.recorder.clone(), info) {
            Ok((h, g)) => (h, Some(g)),
            // Watching the robot matters more than recording it.
            Err(e) => {
                tracing::warn!("recording is off: {e:#}");
                (recorder::Handle::disabled(&format!("{e:#}")), None)
            }
        }
    } else {
        (recorder::Handle::default(), None)
    };

    let camera = if let Some(iface) = &args.robot {
        open_robot(&store, iface)?
    } else if let Some(file) = &args.replay {
        let steps = source::replay::load(file)?;
        tokio::spawn(source::replay::run(store.clone(), steps));
        camera::Handle::default()
    } else {
        tokio::spawn(source::sim::run(store.clone(), args.fault));
        source::sim::camera()?
    };

    let hands = g1core::hands::Hub::new(&cfg.hands.left, &cfg.hands.right);
    if args.replay.is_none() {
        tokio::spawn(hands.clone().run(store.clone()));
    }
    let app = api::App {
        store: store.clone(),
        info: Arc::new(api::Info::new(name.clone(), id, kind)),
        recorder: rec.clone(),
        clients: Arc::default(),
        downloads: Default::default(),
        camera,
        hands: hands.clone(),
        update: cfg.update.dir.clone().map_or_else(Default::default, |dir| {
            let start = "systemctl --user start --no-block g1core-update.service";
            let port = cfg.network.also_paired.then_some(8743);
            update::Handle::new(dir, start.split(' ').map(str::to_owned).collect(), port)
        }),
    };
    let note = net::Note::default();
    tokio::spawn(health::run(
        store,
        cfg.limits.clone(),
        rec,
        app.clients.clone(),
        note.clone(),
        hands,
    ));
    if let Some(interface) = network {
        let access = Arc::new(Access::new(&data_dir));
        let read = args.read.unwrap_or(cfg.network.read);
        let net_port = cfg.network.port(read);
        let second = cfg.network.also_paired && read == config::Read::Open;
        if second {
            tokio::spawn(net::run(
                app.clone(),
                access.clone(),
                data_dir.clone(),
                net::Door {
                    interface: interface.clone(),
                    port: 8743,
                    read: config::Read::Paired,
                    camera: true,
                    main: true,
                },
                args.robot.clone(),
                net::Note::default(),
            ));
        }
        tokio::spawn(net::run(
            app.clone(),
            access,
            data_dir.clone(),
            net::Door {
                interface,
                port: net_port,
                read,
                camera: cfg.network.camera,
                main: !second,
            },
            args.robot.clone(),
            note,
        ));
    }

    tracing::info!("{name} ({kind}): open http://localhost:{port}");
    tokio::select! {
        r = axum::serve(listener, api::router(app, api::Entry::Local)) => r?,
        r = stop_signal() => r?,
    }
    if let Some(g) = rec_guard {
        g.finish();
    }
    tracing::info!("stopped");
    // The vendor library has no orderly shutdown, so do not wait for its threads.
    std::process::exit(0)
}
