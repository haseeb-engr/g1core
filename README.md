# g1core

**See what your Unitree G1 is doing: live data, cameras, alerts and recordings, in the browser and for your own programs.**

One small program on the robot. No ROS, no account, no cloud. It only reads the robot and cannot move it.

![The g1core page: battery, motors, joints, camera and hands](docs/pictures/page.png)

*The page, here with the built-in simulation. You can try it without a robot.*

## Install

On the robot's computer (`ssh unitree@<robot's address>`):

```bash
wget https://github.com/haseeb-engr/g1core/releases/latest/download/install.py
python3 install.py
```

It asks a few questions, such as who may look at the data. No administrator rights are needed, and the robot's own software stays untouched.

**→ [Getting started: the first 10 minutes](docs/getting-started.md)**

> **Not a safety device.** Keep the emergency stop and the remote control at hand.

## What it can do

| | |
|---|---|
| **Live page** | Battery, control mode, 29 joints with angle, speed, torque and temperature, motion sensors, the robot's services |
| **Alerts** | Hot motors, hot hands, low battery, data that stops coming |
| **Cameras** | The head camera and every other USB camera with normal colour pictures, found by themselves |
| **Hands** | Dex3 and two-motor hands (Dex2/5) are recognised. Any other hand or gripper can be added with a [small adapter](docs/api.md#hands-and-grippers) |
| **Flight records** | Always records what the robot did (without pictures), so you can look afterwards. Standard MCAP files, open them with Foxglove |
| **Python** | `for msg in robot.subscribe(joints=20): ...` on any computer |
| **ROS 2** | A [bridge](clients/ros2/README.md) for joint states, motion sensors, battery and cameras. Your PC needs ROS, the robot does not |
| **AI assistants** | Built-in [MCP](docs/api.md#ai-assistants-mcp) server: an assistant such as Claude can read the status and look through the camera |
| **Access control** | You decide: everybody in the network, only people with a code (encrypted), or nobody |
| **Updates** | Signed. One click, or automatic if you want. A version that does not run is taken back by itself |

![An alert about a hot knee motor](docs/pictures/alert.png)

## Use the data

```bash
pip install "git+https://github.com/haseeb-engr/g1core#subdirectory=clients/python"
```

```python
from g1core import Robot

robot = Robot("http://<robot's address>:8701")

for msg in robot.subscribe(joints=20, battery=1):
    if msg.fresh:
        print(msg.topic, msg.data)
```

```python
open("now.jpg", "wb").write(robot.picture().jpeg)   # the head camera
```

Everything is also available over plain HTTP and WebSocket: see the [API](docs/api.md).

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
