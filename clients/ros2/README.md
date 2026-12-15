# ROS 2 bridge

Publishes the live data of one robot as standard ROS 2 messages. Run it on **your** computer; the robot needs no ROS. It only reads: it has no subscribers and cannot move the robot.

Tested with Humble and Foxy.

```bash
python3 -m pip install ./clients/python          # the g1core client, for the Python that ROS uses
mkdir -p ~/ros_ws/src && cp -r clients/ros2/g1core_ros2 ~/ros_ws/src/
cd ~/ros_ws && colcon build && . install/setup.bash
ros2 run g1core_ros2 bridge http://<robot's IP>:8701
```

For a robot called "Robo":

| Topic | Message | Rate |
|---|---|---|
| `/robo/joint_states` | `sensor_msgs/JointState`, names as in Unitree's URDF | 20 Hz |
| `/robo/imu`, `/robo/imu_torso` | `sensor_msgs/Imu` | 20 Hz |
| `/robo/battery` | `sensor_msgs/BatteryState` | 1 Hz |
| `/robo/camera/image_raw/compressed` | `sensor_msgs/CompressedImage`, JPEG 1920 x 1080 | 10 Hz, only while somebody subscribes |
| `/robo/camera_usb_1_2_1/image_raw/compressed` | The same for every other USB camera, named after its socket | 10 Hz, only while somebody subscribes |
| `/diagnostics` | `diagnostic_msgs/DiagnosticArray`: health, mode, motor temperatures | 1 Hz |

- Old data is never published. If a topic goes quiet, look at `/diagnostics`.
- Time stamps use your computer's clock.
- The IMU frames are `robo/imu_in_pelvis` and `robo/imu_in_torso`. To see the robot in RViz, start `robot_state_publisher` in the namespace `robo` with `frame_prefix: robo/`.
- All publishers are reliable with depth 10, so default subscribers work.
- Everybody on your ROS domain can read the data. `ROS_LOCALHOST_ONLY=1` keeps it on your computer.
- The camera topic exists only if the robot's owner shares the camera. Change the rate with `--ros-args -p camera_fps:=5.0` (at most 15; 0 switches it off).
- For nodes that need `sensor_msgs/Image`: `ros2 run image_transport republish compressed raw --ros-args -r in/compressed:=/robo/camera/image_raw/compressed -r out:=/robo/camera/image_raw`.
- The camera has no calibration and no place in TF yet.
- Not included yet: hands, odometry.
- Cameras plugged in later appear after a restart of the bridge.
