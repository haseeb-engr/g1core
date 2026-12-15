# g1core

### One layer between your Unitree G1 and everything you build on it.

Install one small program on the robot. From then on your browser, your Python code, your ROS 2 nodes and your AI assistant all get the same live data, from any computer you allow.

**[Install in 5 minutes](docs/getting-started.md)** · **[API](docs/api.md)** · **[ROS 2](clients/ros2/README.md)** · **[Try it without a robot](docs/development.md#try-it-without-a-robot)**

![The g1core page: battery, motors, joints, camera and hands](docs/pictures/page.png)

*The live page, here with the built-in simulation.*

## Why g1core?

Every G1 project starts with the same work: reach the robot's internal network, set up the SDK, decode its messages, find the right camera, notice when data is old. Then the next colleague does it all again.

g1core does this once, on the robot:

```mermaid
flowchart LR
  R["Unitree G1<br/>joints · sensors · battery<br/>hands · cameras"] --> G(["<b>g1core</b><br/>on the robot"])
  G --> W["Browser<br/>live page, alerts"]
  G --> P["Python<br/>a few lines"]
  G --> O["ROS 2<br/>standard topics"]
  G --> A["AI assistants<br/>MCP"]
  G --> H["Any language<br/>HTTP, WebSocket"]
```

| You want to | Without g1core | With g1core |
|---|---|---|
| **See how the robot is** | Write a program, or look at raw messages | Open a web page |
| **Read joints in Python** | SDK, DDS and access to the internal network on every PC | `robot.subscribe(joints=20)` over normal WiFi |
| **Use ROS 2** | Convert Unitree's own messages yourself | Ready topics such as `JointState`, `Imu` and `BatteryState`. The robot itself needs no ROS |
| **Get camera pictures** | Find the right device; its number changes with every extra camera | `robot.picture()`. All USB cameras are found by themselves |
| **Use another hand or gripper** | Another format for every hand | One form for all hands |
| **Know why it stopped** | Hope that somebody was recording | The flight record was already running |
| **Share with colleagues** | Give them the robot's password | Give them a link or a personal code. They can look, not move |

## What you get

**🤖 ROS 2 without ROS on the robot.** Run the [bridge](clients/ros2/README.md) on your PC and get standard messages, ready for RViz, rosbag and your own nodes:

```
/robo/joint_states                    sensor_msgs/JointState         20 Hz
/robo/imu   /robo/imu_torso           sensor_msgs/Imu                20 Hz
/robo/battery                         sensor_msgs/BatteryState        1 Hz
/robo/camera/image_raw/compressed     sensor_msgs/CompressedImage    10 Hz
/diagnostics                          health, mode, temperatures      1 Hz
```

Every robot has its own name in front, so several robots do not mix.

**🐍 Python in a few lines.** On any computer, without the Unitree SDK:

```bash
pip install "git+https://github.com/haseeb-engr/g1core#subdirectory=clients/python"
```

```python
from g1core import Robot

robot = Robot("http://<robot's address>:8701")
open("now.jpg", "wb").write(robot.picture().jpeg)      # the head camera

for msg in robot.subscribe(joints=20, battery=1):      # live data
    if msg.fresh:                                      # never mistake old data for new
        print(msg.topic, msg.data)
```

**🧠 Let an AI look at your robot.** The built-in [MCP server](docs/api.md#ai-assistants-mcp) lets an assistant such as Claude read the status and look through the camera. Ask "Is the robot OK? What is in front of it?" It can only look.

**📷 All cameras.** The head camera and every other USB camera with normal colour pictures, for example on the wrist. Plug it in, choose it, done.

**✋ Any hand.** Dex3 and two-motor hands (Dex2/5) are recognised. Everything else joins with a [small adapter](docs/api.md#hands-and-grippers).

**🔥 Alerts before it gets expensive.** Hot motors, hot hands, low battery, data that stops coming.

![An alert about a hot knee motor](docs/pictures/alert.png)

**⏺️ A flight recorder.** Joints, sensors, battery and alerts are recorded all the time as standard MCAP files for Foxglove. The oldest are deleted by themselves.

**🔒 Safe to leave running.** g1core has no function that moves the robot. You decide who may look: everybody in the network, only people with a personal code (encrypted), or nobody. No account and no cloud.

**⬆️ Always up to date.** Signed updates with one click, or automatic if you want. A version that does not run is taken back by itself.

**🪶 Small.** On our robots it uses less than a tenth of one processor core and under 50 MB of memory.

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

**Yes, if** you do research, teaching or demonstrations with a G1 EDU and want to start with your idea instead of the plumbing.

**Not for** moving the robot or for fast control loops: g1core gives joint data 20 times per second and only reads. Use the Unitree SDK for control. Both run side by side.

## What has been tested

| | |
|---|---|
| Robots | Three G1 EDU with 29 joints, Unitree packages 1.5.3 and 1.5.8 |
| Hands | Two-motor hands on two robots. Dex3: not yet on a real robot |
| Cameras | Head camera (RealSense D435i) and one extra USB camera |
| ROS 2 | Humble. Foxy: cameras not tested |
| Not supported | G1 without the development computer (PC2) |

This is an early version. The API may still change before 1.0. Please report problems under [Issues](https://github.com/haseeb-engr/g1core/issues).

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
