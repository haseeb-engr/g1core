# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Publishes the data of one robot as standard ROS 2 messages.

    ros2 run g1core_ros2 bridge http://172.16.0.5:8701

It only publishes. Old data is never published, so a topic that goes quiet
means that the robot's data stopped.
"""

import array
import re
import sys
import threading

import rclpy
from diagnostic_msgs.msg import DiagnosticArray, DiagnosticStatus, KeyValue
from rclpy.duration import Duration
from rclpy.executors import ExternalShutdownException
from rclpy.node import Node
from rclpy.utilities import remove_ros_args
from sensor_msgs.msg import BatteryState, CompressedImage, Imu, JointState

from g1core import LoginError, Robot

RATES = {"joints": 20, "imu": 20, "imu_torso": 20, "battery": 1, "mode": 1, "motors": 1, "health": 1}
LEVELS = {
    "ok": DiagnosticStatus.OK,
    "warning": DiagnosticStatus.WARN,
    "critical": DiagnosticStatus.ERROR,
}
RETRY_S = 2.0
MAX_PICTURE_AGE_MS = 1000


def ros_name(name):
    """ "Simulated G1" -> "simulated_g1" """
    n = re.sub(r"[^a-z0-9]+", "_", name.lower()).strip("_")
    return n if n and n[0].isalpha() else "robot_" + n if n else "robot"


def joint_state(d, joint_names):
    m = JointState()
    for i, name in enumerate(joint_names):
        # Robots with 23 joints have no motor in some places.
        if d["q"][i] is not None:
            m.name.append(name + "_joint")  # as in Unitree's URDF
            m.position.append(float(d["q"][i]))
            m.velocity.append(_number(d["dq"][i]))
            m.effort.append(_number(d["tau"][i]))
    return m


def imu(d):
    m = Imu()
    w, x, y, z = d["quat_wxyz"]
    m.orientation.w, m.orientation.x, m.orientation.y, m.orientation.z = map(float, (w, x, y, z))
    a, b = m.angular_velocity, m.linear_acceleration
    a.x, a.y, a.z = map(float, d["gyro"])
    b.x, b.y, b.z = map(float, d["accel"])
    return m  # covariances stay 0, which means "unknown"


def battery(d):
    m = BatteryState()
    nan = float("nan")
    m.voltage = float(d["voltage_v"])
    m.current = float(d["current_a"])
    m.percentage = d["charge_pct"] / 100.0
    m.charge = m.capacity = m.design_capacity = nan
    if hasattr(m, "temperature"):  # not in Foxy
        m.temperature = float(max(d["temperature_c"])) if d["temperature_c"] else nan
    m.cell_voltage = [float(v) for v in d["cells_v"]]
    m.present = True
    return m


def _number(v):
    return float("nan") if v is None else float(v)


def status(name, hardware, level, message, values):
    return DiagnosticStatus(
        name=name, hardware_id=hardware, level=level, message=message,
        values=[KeyValue(key=k, value="unknown" if v is None else str(v)) for k, v in values],
    )


class Bridge(Node):
    def __init__(self, address):
        super().__init__("g1core_bridge")
        self.address = address
        self.out = {}
        self.identity = None
        self.stop = threading.Event()
        self.fps = self.declare_parameter("camera_fps", 10.0).value

    def setup(self, info):
        if self.identity is None:
            self.identity = info["id"]
            self.label = info["name"]
            self.ns = ros_name(info["name"])
            self.joint_names = info["joint_names"]
            # Reliable on purpose: subscribers with default settings would
            # silently receive nothing from a "best effort" publisher.
            for topic, kind, name in (
                ("joints", JointState, "joint_states"),
                ("imu", Imu, "imu"),
                ("imu_torso", Imu, "imu_torso"),
                ("battery", BatteryState, "battery"),
            ):
                self.out[topic] = self.create_publisher(kind, "/{}/{}".format(self.ns, name), 10)
            if info.get("camera") == "yes" and self.fps > 0:
                # The name is the one image_transport expects. Only the newest
                # picture counts, so nothing is queued.
                try:
                    cameras = [c["id"] for c in Robot(self.address).cameras()]
                except Exception:  # g1core before 0.3
                    cameras = ["head"]
                for c in cameras:
                    own = "camera" if c == "head" else "camera_" + ros_name(c)
                    name = "/{}/{}/image_raw/compressed".format(self.ns, own)
                    out = self.create_publisher(CompressedImage, name, 1)
                    frame = "{}/{}_optical".format(self.ns, "head_camera" if c == "head" else own)
                    threading.Thread(target=self.watch, args=(c, out, frame), daemon=True).start()
            self.diagnostics = self.create_publisher(DiagnosticArray, "/diagnostics", 10)
        elif self.identity != info["id"]:
            raise ValueError("another robot now answers at {}; restart the bridge".format(self.address))
        self.get_logger().info("publishing {} under /{}".format(self.label, self.ns))
        if info["source"] != "robot":
            self.get_logger().warning("This is NOT a live robot but a {}".format(info["source"]))

    def publish(self, msg):
        if not msg.fresh or msg.data is None:
            return
        d = msg.data
        # Our own clock, so that it fits TF and other nodes even if the
        # robot's clock is wrong.
        stamp = (self.get_clock().now() - Duration(nanoseconds=int(msg.age_ms * 1e6))).to_msg()
        if msg.topic in self.out:
            if msg.topic == "joints":
                m = joint_state(d, self.joint_names)
            elif msg.topic == "battery":
                m = battery(d)
            else:
                m = imu(d)
                link = "imu_in_pelvis" if msg.topic == "imu" else "imu_in_torso"
                m.header.frame_id = "{}/{}".format(self.ns, link)
            m.header.stamp = stamp
            self.out[msg.topic].publish(m)
            return
        a = DiagnosticArray()
        a.header.stamp = stamp
        a.status = [self.diagnose(msg.topic, d)]
        self.diagnostics.publish(a)

    def watch(self, camera, out, frame):
        """Fetches pictures only while somebody subscribes to them."""
        while not self.stop.is_set():
            if out.get_subscription_count() == 0:
                self.stop.wait(0.5)
                continue
            try:
                for p in Robot(self.address).pictures(fps=self.fps, camera=camera):
                    if p.age_ms > MAX_PICTURE_AGE_MS:
                        continue  # held up on the way
                    m = CompressedImage()
                    age = Duration(nanoseconds=int(p.age_ms * 1e6))
                    m.header.stamp = (self.get_clock().now() - age).to_msg()
                    m.header.frame_id = frame
                    m.format = "jpeg"
                    m.data = array.array("B", p.jpeg)  # bytes would be checked one by one
                    if self.stop.is_set() or out.get_subscription_count() == 0:
                        break
                    out.publish(m)
            except Exception as e:
                if self.stop.is_set():
                    return
                self.get_logger().warning("no picture from camera {}: {}; trying again".format(camera, e))
                self.stop.wait(5.0)

    def diagnose(self, topic, d):
        name = "{}: {}".format(self.label, topic)
        if topic == "health":
            text = "; ".join(x["text"] for x in d["alerts"]) or "All good"
            return status(name, self.identity, LEVELS.get(d["level"], DiagnosticStatus.STALE), text, [])
        if topic == "mode":
            level = DiagnosticStatus.WARN if d["error"] else DiagnosticStatus.OK
            text = d["error"] or d["fsm_name"] or "unknown"
            return status(name, self.identity, level, text, [
                ("fsm_id", d["fsm_id"]), ("motion_service", d["motion_service"]), ("mode_machine", d["mode_machine"]),
            ])
        # Limits are judged by the agent and arrive with "health".
        temps = list(zip(self.joint_names, d["temperature_c"]))
        return status(name, self.identity, DiagnosticStatus.OK, "Motor temperatures in °C", temps)

    def run(self):
        while not self.stop.is_set():
            try:
                robot = Robot(self.address)
                self.setup(robot.info())
                for msg in robot.subscribe(**RATES):
                    if self.stop.is_set():
                        return
                    self.publish(msg)
            except (LoginError, OSError) as e:  # includes lost connections
                if not self.stop.is_set():
                    self.get_logger().warning("no data: {}; trying again".format(e))
                self.stop.wait(RETRY_S)
            except Exception as e:
                if not self.stop.is_set():
                    self.get_logger().fatal("stopped: {}".format(e))
                    self.failed = True
                    rclpy.try_shutdown() if hasattr(rclpy, "try_shutdown") else rclpy.shutdown()
                return

    failed = False


def main():
    args = remove_ros_args(sys.argv)[1:]
    if len(args) != 1 or args[0].startswith("-"):
        print("usage: ros2 run g1core_ros2 bridge ADDRESS_OR_PAIRED_NAME", file=sys.stderr)
        return 2
    rclpy.init()
    node = Bridge(args[0])
    worker = threading.Thread(target=node.run, daemon=True)
    worker.start()
    try:
        rclpy.spin(node)
    except (KeyboardInterrupt, ExternalShutdownException):
        pass
    node.stop.set()
    worker.join(2)
    if rclpy.ok():
        rclpy.shutdown()
    return 1 if node.failed else 0
