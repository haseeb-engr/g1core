# Development

## Try it without a robot

Needs Rust 1.88+ and Node 20+.

```bash
(cd web && npm ci && npm run build)
cargo run --release
```

Open <http://localhost:8700>. Add `--fault hot-motor` or `--fault low-battery` to see alerts, or `--replay FILE` to play a flight record.

## Build for the robot

Needs Docker and a checkout of [unitree_sdk2](https://github.com/unitreerobotics/unitree_sdk2) in `vendor/`.

```bash
docker build -t g1fleet-cross:20.04 cross
cross/build.sh build --release -p g1core --features sdk
```

The result is in `target-robot/aarch64-unknown-linux-gnu/release/`: `g1core`, `g1ctl` and the folder `lib`. Copied to a folder on the robot, it also runs without installation:

```bash
./g1core --robot eth0                       # only on the robot: http://localhost:8700
./g1core --robot eth0 --network wlan0       # everybody in that WiFi can look, port 8701
./g1core --robot eth0 --network wlan0 --read paired     # only with a code, port 8743
```

## Parts

| Folder | Content |
|---|---|
| `crates/g1core` | The program on the robot and the command line tool `g1ctl` |
| `crates/g1-dds` | The only part that talks to the robot. It can subscribe and ask, not command |
| `web` | The page |
| `clients` | Python and ROS 2 |
| `deploy` | Installer, services, the voice after switching on |
| `update` | Signed releases and the updater |

## Tests

```bash
cargo test && cargo clippy --all-targets -- -D warnings
python3 deploy/test_install.py
python3 update/test_update.py
```

## Voice

"G1 Core started." is spoken by a separate program, `g1say` (build with `cross/build-say.sh`); g1core itself only reads. The recordings were made with Piper (`en_US-john-medium` and `en_US-kristin-medium`, trained on public domain recordings).
