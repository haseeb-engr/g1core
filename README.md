# g1fleet

Software for one or more Unitree G1 robots, in two parts:

- **g1core** runs on each robot and works on its own. If you have one robot, this is all you need.
- **g1fleet** will manage several robots by connecting to the g1core on each. *Not built yet.*

## g1core

Monitoring for the Unitree G1: one small program on the robot, a web page, a command line tool and an API for your own projects. No ROS, no account, no data leaves the robot's network.

> **Not a safety device.** Keep the emergency stop and the remote control at hand.
> It can only *read* the robot. It has no function that moves it.

Status: early development (0.1). Tested on three G1 EDU robots with 29 joints.

## Try it without a robot

Needs Rust 1.88+ and Node 20+.

```bash
(cd web && npm ci && npm run build)
cargo run --release
```

Open <http://localhost:8700>. Add `--fault hot-motor` or `--fault low-battery` to see alerts, or `--replay FILE` to play a recording.

## On a robot

Build on your PC (needs Docker and a checkout of `unitree_sdk2` in `vendor/`):

```bash
docker build -t g1fleet-cross:20.04 cross
cross/build.sh build --release -p g1core --features sdk
```

Copy `g1core`, `g1ctl` and the folder `lib` from `target-robot/aarch64-unknown-linux-gnu/release/` into `~/g1core` on the robot's development computer. Nothing else is installed. There:

```bash
./g1core --robot eth0
./g1ctl status
```

From your PC: `ssh -L 8700:localhost:8700 unitree@<robot>`, then open <http://localhost:8700>.

### Access for other computers

```bash
./g1core --robot eth0 --network wlan0     # everybody on that WiFi can look
```

Open `http://<robot's IP address>:8701`. No login, not encrypted: anyone on that network can see the live data and the flight records. They can only look.

To let only certain people look, encrypted:

```bash
./g1core --robot eth0 --network wlan0 --read paired     # in a second terminal:
./g1core pair "Anna"                      # prints a one-time code
./g1core clients                          # who has access
./g1core revoke ID                        # withdraw it
```

With `--read paired`, connections are encrypted (TLS 1.3), everybody has their own access, and there is no default password. The robot's internal network is never opened. g1core does not restrict other software: SSH, the Unitree SDK and ROS keep working as before. Whoever gets the code within its 10 minutes can use it once, so send it privately.

### Start with the robot

Copy `deploy/g1core.service` to `~/.config/systemd/user/` on the robot, then:

```bash
loginctl enable-linger
systemctl --user daemon-reload && systemctl --user enable --now g1core
```

Optional: `deploy/g1core-announce.service` makes the robot say "G1 Core started." once per boot, when live data arrives. It needs `announce.sh`, `started.wav` and `g1say` (build with `cross/build-say.sh`) next to g1core. The voice is male; for a female voice, copy `started-female.wav` to the robot as `started.wav`. Both were made with Piper (`en_US-john-medium` and `en_US-kristin-medium`, trained on public domain recordings). Speaking is a separate program; g1core itself only reads.

### Updates

g1core can look for new versions and install them from its own page after a click. Releases are signed, and a version that does not run is taken back. Setup and details: [update/README.md](update/README.md).

### Hands and grippers

Dex3 and two-motor hands (Dex2/5) are recognised by themselves. Any other hand can be added with a small adapter program: see [docs/api.md](docs/api.md#hands-and-grippers).

## Use the data in your project

See [docs/api.md](docs/api.md).

## Licence

Developed by **[Muhammad Haseeb](https://github.com/haseeb-engr)** (muhammad.haseeb@iosb-ina.fraunhofer.de), Fraunhofer IOSB-INA. Licence: Apache-2.0. Not affiliated with Unitree Robotics. Licences of the software it is built with: `THIRD-PARTY-LICENSES.txt` in each release.
