# g1core

### Build your G1 project. Skip the plumbing.

The developer layer for the Unitree G1: one small program on the robot, and your code gets clean live data in **Python, ROS 2, HTTP or through an AI assistant**. No SDK on your PC, no DDS setup, no ROS on the robot.

```python
from g1core import Robot

robot = Robot("http://<robot's address>:8701")

for msg in robot.subscribe(joints=20, battery=1):
    print(msg.topic, msg.data)
```

That is the whole program.

**[Install in 5 minutes](docs/getting-started.md)** · **[API](docs/api.md)** · **[ROS 2](clients/ros2/README.md)** · **[Develop without a robot](docs/development.md#try-it-without-a-robot)**

![The G1 sends its data to g1core on the robot; browser, Python, ROS 2, AI assistants and any other language get it from there](docs/pictures/overview.svg)

## The work you no longer do

| You need | The usual way | With g1core |
|---|---|---|
| **Joint data on your PC** | Install the SDK, set up DDS, get into the robot's internal network | `robot.subscribe(joints=20)` over normal WiFi |
| **ROS 2 topics** | Write a converter for Unitree's own messages | Ready `JointState`, `Imu`, `BatteryState`, `CompressedImage` |
| **A camera picture** | Find the right device; its number changes with every extra camera | `robot.picture()` |
| **Another hand or gripper** | New format, new code everywhere | One form for every hand. Write one [small adapter](docs/api.md#hands-and-grippers), and the page, Python and the API know it |
| **To know if a value is old** | Find out after the bug | `msg.fresh` and `msg.age_ms` on every message. Unknown is `null`, never zero |
| **To find out why it failed** | Hope that somebody was recording | The flight record was already running |
| **To give a colleague access** | The robot's password | A link or a personal code. They can look, not move |

## Made for developers

**🐍 Python.** On any computer, one dependency, with type hints:

```bash
pip install "git+https://github.com/haseeb-engr/g1core#subdirectory=clients/python"
```

```python
open("now.jpg", "wb").write(robot.picture().jpeg)   # one camera picture
for p in robot.pictures(fps=10):                    # or a stream, for your vision model
    process(p.jpeg)
```

**🤖 ROS 2.** Start the [bridge](clients/ros2/README.md) on your PC and use standard messages with RViz, rosbag and your own nodes:

```
/robo/joint_states                    sensor_msgs/JointState         20 Hz
/robo/imu   /robo/imu_torso           sensor_msgs/Imu                20 Hz
/robo/battery                         sensor_msgs/BatteryState        1 Hz
/robo/camera/image_raw/compressed     sensor_msgs/CompressedImage    10 Hz
/diagnostics                          health, mode, temperatures      1 Hz
```

Every robot has its own name in front, so several robots do not mix.

**🌐 Any other language.** Plain HTTP and WebSocket with JSON:

```bash
curl "http://<robot's address>:8701/v1/topics/battery"     # the latest value
curl "http://<robot's address>:8701/v1/topics"             # all topics with their JSON schema
```

**🧠 AI assistants.** Connect Claude Code with one line, then ask "Is the robot OK? What is in front of it?" The assistant can read and look, nothing else.

```bash
claude mcp add --transport http robo "http://<robot's address>:8701/mcp"
```

**💻 No robot on your desk? Keep working.** The built-in simulation has the same API. Give it a problem to test your error handling, or play back what a real robot did:

```bash
cargo run --release -- --fault hot-motor
cargo run --release -- --replay flight-record.mcap
```

**🧩 Open.** Apache-2.0: use it in research and in products, change it, build on it.

## And a page for everybody else

The same data without any code: battery, 29 joints, cameras, hands, alerts and recordings.

![The g1core page: battery, motors, joints, camera and hands](docs/pictures/page.png)

*Here with the built-in simulation.*

- **Alerts** for hot motors, hot hands, low battery and data that stops coming
- **All cameras:** the head camera and every other USB camera with normal colour pictures, found by themselves
- **Flight recorder:** joints, sensors, battery and alerts, always on, as standard MCAP files for Foxglove
- **You decide who may look:** everybody in the network, only people with a personal code (encrypted), or nobody. No account, no cloud
- **Signed updates** with one click, or automatic. A version that does not run is taken back by itself
- **Small:** on our robots less than a tenth of one processor core and under 50 MB of memory

## Install

On the robot's computer (`ssh unitree@<robot's address>`):

```bash
wget https://github.com/haseeb-engr/g1core/releases/latest/download/install.py
python3 install.py
```

It asks a few questions and shows you what to open. No administrator rights are needed, the robot's own software stays untouched, and one command removes it again.

**→ [Getting started: the first 10 minutes](docs/getting-started.md)**

> **Not a safety device.** Keep the emergency stop and the remote control at hand.

## Is it right for you?

**Yes, if** you build something with a G1 EDU, such as perception, data analysis, monitoring, teaching or a demonstration, and want to start with your idea.

**Not for** moving the robot or for fast control loops: g1core gives joint data 20 times per second and only reads. Use the Unitree SDK for control. Both run side by side.

## What has been tested

| | |
|---|---|
| Robots | Three G1 EDU with 29 joints, Unitree packages 1.5.3 and 1.5.8 |
| Hands | Two-motor hands on two robots. Dex3: not yet on a real robot |
| Cameras | Head camera (RealSense D435i) and one extra USB camera. Plugging in while g1core runs: not yet |
| ROS 2 | Humble. Foxy: cameras not tested |
| Not supported | G1 without the development computer (PC2) |

This is an early version. The API may still change before 1.0. Please report problems under [Issues](https://github.com/haseeb-engr/g1core/issues).

## Contribute

An adapter for your hand, a fix or an idea is welcome: open an [issue](https://github.com/haseeb-engr/g1core/issues) or a pull request. [Development](docs/development.md) shows how to build and test.

## Documentation

- [Getting started](docs/getting-started.md): install, look, share, update, remove
- [API](docs/api.md): topics, Python, HTTP, cameras, hands, AI assistants
- [ROS 2 bridge](clients/ros2/README.md)
- [Development](docs/development.md): try it without a robot, build it yourself
- [How updates work](update/README.md)

Planned: **g1fleet**, one page for several robots, on top of g1core. *Not built yet.*

## Licence

Developed by **[Muhammad Haseeb](https://github.com/haseeb-engr)** (muhammad.haseeb@iosb-ina.fraunhofer.de), Fraunhofer IOSB-INA.

Licence: [Apache-2.0](LICENSE). Not affiliated with Unitree Robotics. Licences of the software it is built with: `THIRD-PARTY-LICENSES.txt` in each release.
