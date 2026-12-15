// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
// C interface between the Unitree C++ SDK and Rust. Plain data only.
//
// READ ONLY BY CONSTRUCTION: this interface has no function that publishes a
// message and no way to pass an API id. Keep it that way; control belongs in a
// separate library that monitoring builds do not link.
#pragma once
#include <cstddef>
#include <cstdint>

extern "C" {

struct G1Motor { float q, dq, tau, vol; int16_t temperature[2]; uint32_t state; uint8_t mode; };
struct G1Imu { float quat[4], gyro[3], acc[3], rpy[3]; int16_t temperature; };
struct G1Low { G1Motor motor[35]; G1Imu imu; uint32_t version[2]; uint32_t tick; uint8_t mode_pr, mode_machine; };
struct G1Battery {
  uint16_t cell_mv[40]; uint32_t voltage[3]; int32_t current; uint32_t state[5];
  int16_t temperature[12]; uint16_t cycle; uint8_t soc, soh, version_high, version_low;
};
struct G1Board { float value[6]; uint32_t state[6]; uint16_t fan[6]; int16_t temperature[6]; };
struct G1Hand {
  G1Motor motor[8]; float pressure[12][12]; uint32_t error[2];
  float power_v, power_a; uint32_t n_motor, n_pad;
};
struct G1Odom { float position[3], velocity[3], yaw_speed, body_height, quat[4]; uint32_t error_code; };

enum G1Topic : int32_t {
  G1_LOW = 0, G1_BATTERY = 1, G1_BOARD = 2, G1_TORSO_IMU = 3,
  G1_HAND_LEFT = 4, G1_HAND_RIGHT = 5, G1_ODOM = 6,
};
enum G1Query : int32_t { G1_Q_FSM_ID = 0, G1_Q_SERVICES = 1, G1_Q_MOTION_MODE = 2 };

// `data` points to the struct matching `topic` and is valid only during the call.
// `received` counts every message on the topic, including ones skipped by the rate limit.
typedef void (*G1Callback)(int32_t topic, const void *data, uint64_t received);

// All return 0 on success; on failure a message is written to err.
int32_t g1_open(const char *iface, G1Callback cb, char *err, size_t err_len);
int32_t g1_subscribe(int32_t topic, const char *name, uint32_t min_interval_ms, char *err, size_t err_len);
// Returns the robot's own result code; reply is NUL terminated. Blocks up to the timeout.
int32_t g1_query(int32_t query, char *reply, size_t reply_len, char *err, size_t err_len);
// Asks the robot's video service for its newest picture (JPEG). It only reads.
int32_t g1_picture(uint8_t *data, size_t cap, size_t *size, char *err, size_t err_len);
// Size of each struct as compiled here, for the check on the Rust side.
size_t g1_sizeof(int32_t topic);
}
