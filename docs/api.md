# g1core API v1

Three ways in:

| | Address | Login |
|---|---|---|
| On the robot's own computer (or through SSH) | `http://localhost:8700` | none |
| From another computer, reading open (`--network wlan0`) | `http://<robot's IP>:8701` | none, not encrypted |
| From another computer, reading restricted (`--read paired`) | `https://<robot's IP>:8743` | one-time pairing |

The API only reads the robot's data. No ROS needed.

## Pairing

Only needed when the owner restricted reading.

The owner runs `g1core pair "Anna"` on the robot and gives you what it prints. The code works once, for 10 minutes.

- **Browser:** open the address. The robot uses its own certificate, so the browser warns on the first visit. Compare the SHA-256 fingerprint **before** you enter the code; a browser cannot do this for you.
- **Python:** `python3 -m g1core pair "g1core://..."`. The fingerprint is checked before anything is sent.
- **Other programs:** check that the SHA-256 of the server's certificate (DER) equals `cert` in the link, then `POST /v1/pair` with `{"code": "..."}`. Send the returned token as `Authorization: Bearer ...` with every request and trust only that certificate. TLS 1.3 is required.

Withdrawn or expired access gives status 401, and open streams and downloads are cut off within 5 seconds.

## Paths

| Path | Content |
|---|---|
| `/v1/info` | Name, identity, data source (`robot`, `simulation`, `replay`), joint names |
| `/v1/topics` | All topics with description and JSON schema |
| `/v1/topics/{name}` | Latest value of one topic |
| `/v1/ws` | Live stream (WebSocket) |
| `/v1/session` | Whether a login is needed and whose it is |
| `/v1/logout` (POST) | Gives up your own access |
| `/v1/flight-records`, `/v1/flight-records/{name}` | List and download flight records: what the robot did, recorded all the time (MCAP, open with Foxglove) |

## Topics

| Topic | Rate on a G1 | Content |
|---|---|---|
| `joints` | 20/s | Angle, speed, torque of 29 joints |
| `imu`, `imu_torso` | 20/s | Motion sensors |
| `odom` | about 18/s | Estimated position and velocity; drifts |
| `hands` | 10/s | **Use this one.** Both hands in one form, whatever their kind: `kind`, `grip` (`open`, `closed`, `blocked` = probably holds something, `between`, `unknown`), `closed_pct`, `temperature_c`, `fault`. A side is `null` if no hand is known there |
| `hand_left`, `hand_right` | up to 20/s | Dex3 hands, if they send data |
| `hand_motors` | 20/s | Hands with two motors each (Dex2/5): `grip` per hand is `open`, `closed`, `blocked` (probably holds something), `between` or `unknown` (motors off) |
| `motors`, `battery`, `mode`, `health` | 1/s | Temperatures, charge, control mode, alerts |
| `services` | every 5 s | Programs on the robot's internal computer |

## Live stream

Send the topics you want with the highest rate per second. Sending again replaces the choice.

```json
{"subscribe": {"joints": 20, "battery": 1}}
```

You receive messages like this:

```json
{"topic": "battery", "seq": 12, "t_ns": 1797336089922916738, "sent_ms": 8123, "age_ms": 3, "fresh": true, "data": {"charge_pct": 66}}
```

- `null` means *not known*, never zero.
- `fresh` says whether the value may be treated as current, and `age_ms` how old it is, **at the moment it was sent**. The limit for each topic is `stale_after_ms` in `/v1/topics`.
- Messages can be delayed on the way. `sent_ms` and `now_ms` in `/v1/info` use the same steady clock, so you can measure the delay. The Python client and the web page already do this.
- Read the connection continuously. The agent never queues old values, but the network does if you stop reading. `seq` shows skipped values.
- `t_ns` uses the robot's clock, which may be wrong by minutes.

## Python

```bash
pip install ./clients/python
```

```python
from g1core import Robot

# or Robot("Robo") after pairing
for msg in Robot("http://172.16.0.5:8701").subscribe(joints=20, battery=1):
    if msg.fresh:
        print(msg.topic, msg.data)
```

## Compatibility

Within `v1`, fields may be added but never renamed, removed or given a new meaning. Ignore fields you do not know. **Until version 1.0 of g1core this is a goal, not a promise.**

## Camera

| Path | Content |
|---|---|
| `/v1/cameras` | All cameras that are plugged in now: `id` and `name`. The first is always the head camera, `head` |
| `/v1/camera.jpg` | The current picture of the head camera, JPEG. Headers `X-Seq`, `X-Time-Ns`, `X-Age-Ms` (age when sent) and `X-Sent-Ms` (same clock as `now_ms` in `/v1/info`) |
| `/v1/camera.mjpeg?fps=5` | Moving picture for browsers and programs, up to 15 per second |

Both give the head camera unless you add `camera=<id>`, for example `/v1/camera.jpg?camera=usb-1-2.1`.

```python
for p in robot.pictures(fps=5):
    open("latest.jpg", "wb").write(p.jpeg)

print(robot.cameras())                        # [{"id": "head", ...}, {"id": "usb-1-2.1", ...}]
print(len(robot.picture("usb-1-2.1").jpeg))
```

On a G1 the picture is 1920 x 1080 and about 200 KB, so 15 per second need about 24 Mbit/s. Six streams can run at once. Pictures are not recorded. If the camera fails or freezes, the stream ends instead of showing an old picture.

**Any number of cameras, without settings.** Every USB camera with normal colour pictures appears by itself, also when it is plugged in later. Its id names the USB socket, so two cameras of the same kind stay apart; it changes if you use another socket. Extra cameras give up to 1280 x 800. Depth and infrared pictures are not offered.

The head camera's pictures come from Unitree's camera service. That service fails when another camera is plugged in, because it opens a fixed device number. g1core notices this and then starts the service itself with the right camera, found by its name (RealSense D435i).

Cameras are opened only while somebody is watching and released five seconds later. Only one program can use a camera at a time: while another one has it, g1core reports that, and while somebody watches in g1core, others cannot open it. Unitree's own service, where it runs, is never stopped.

Pictures can show people. They are therefore not part of open reading unless the owner writes `camera = true` under `[network]`, which then counts for every camera; `/v1/info` says `camera: "not_shared"` then. On the robot itself and for paired computers the camera is always available.

## Hands and grippers

g1core recognises two kinds by itself: `two_motor` (Dex2/5) and `dex3`. Any other hand needs an adapter: a small program on the robot that reads the hand and reports it.

```python
from g1core import Robot                  # on the robot itself
Robot().report_hand("left", "my_gripper", closed_pct=40, temperature_c=35)
```

Send at least twice a second; after one second of silence the hand disappears and an alert appears. Start from `clients/python/examples/hand_adapter.py`. Without Python: `POST http://localhost:8700/v1/hands/left` with `{"kind": "my_gripper", "closed_pct": 40}`. Reports are accepted only from the robot's own computer. They tell g1core what a hand does; they cannot move it.

Normally nothing has to be set. To fix the kind, so that a missing hand raises an alert:

```toml
[hands]
left = "my_gripper"     # or "auto", "none", "two_motor", "dex3"
right = "none"
```

For a Dex3, `grip` is `unknown`: where it counts as closed depends on the grasp. Its finger angles are in `hand_left` and `hand_right`.

## Updates

`GET /v1/update` says which version runs and whether a newer one is known. Starting an update (`POST /v1/update`, or `POST /v1/update/file` with a release file) is possible only on the robot itself and for paired computers. It replaces g1core, nothing else.

## AI assistants (MCP)

`/mcp` lets an assistant look at the robot through the Model Context Protocol (streamable HTTP). In Claude Code:

```bash
claude mcp add --transport http robo http://<robot's IP>:8701/mcp
```

Tools: `get_status`, `read_topic`, `list_flight_records`, and `look` (one camera picture) where the camera is shared. All of them only read. What the assistant reads is sent to the company that runs it.
