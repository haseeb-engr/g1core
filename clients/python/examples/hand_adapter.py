# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Template: shows your own hand or gripper in g1core.

Run it on the robot, next to g1core. Replace read_hand() with the code that
reads your hand. This program only reports; it must not move the hand.
"""
import math
import time

from g1core import Robot

KIND = "my_gripper"  # any name: a-z, 0-9, _ and -


def read_hand(side):
    """Returns percent closed and temperature. Here: invented values."""
    return round(50 + 50 * math.sin(time.time())), 30


robot = Robot()
while True:
    for side in ("left", "right"):
        try:
            closed, temperature = read_hand(side)
            robot.report_hand(side, KIND, closed, temperature_c=temperature)
        except OSError as e:  # g1core restarts during an update
            print("g1core does not answer:", e)
    time.sleep(0.1)
