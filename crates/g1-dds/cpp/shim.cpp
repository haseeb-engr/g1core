// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
#include "shim.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

#include <unitree/idl/go2/SportModeState_.hpp>
#include <unitree/idl/hg/BmsState_.hpp>
#include <unitree/idl/hg/HandState_.hpp>
#include <unitree/idl/hg/IMUState_.hpp>
#include <unitree/idl/hg/LowState_.hpp>
#include <unitree/idl/hg/MainBoardState_.hpp>
#include <unitree/robot/channel/channel_subscriber.hpp>
#include <unitree/robot/client/client.hpp>
#include <unitree/robot/go2/video/video_client.hpp>

namespace hg = unitree_hg::msg::dds_;
namespace go = unitree_go::msg::dds_;

namespace {

constexpr int32_t kException = -10001;
constexpr float kQueryTimeoutS = 1.0f;

void put(char *dst, size_t len, const std::string &s) {
  if (!dst || !len) return;
  const size_t n = std::min(len - 1, s.size());
  std::memcpy(dst, s.data(), n);
  dst[n] = 0;
}

template <class F> int32_t guarded(char *err, size_t len, F &&f) {
  try {
    return f();
  } catch (const std::exception &e) {
    put(err, len, e.what());
  } catch (...) {
    put(err, len, "unknown C++ exception");
  }
  return kException;
}

template <class T, size_t N, class A> void copy(T (&dst)[N], const A &src) {
  static_assert(std::tuple_size<A>::value == N, "message definition changed");
  std::copy(src.begin(), src.end(), dst);
}

G1Motor flat(const hg::MotorState_ &m) {
  G1Motor o{};
  o.q = m.q(); o.dq = m.dq(); o.tau = m.tau_est(); o.vol = m.vol();
  copy(o.temperature, m.temperature());
  o.state = m.motorstate(); o.mode = m.mode();
  return o;
}
G1Imu flat(const hg::IMUState_ &m) {
  G1Imu o{};
  copy(o.quat, m.quaternion()); copy(o.gyro, m.gyroscope());
  copy(o.acc, m.accelerometer()); copy(o.rpy, m.rpy());
  o.temperature = m.temperature();
  return o;
}
G1Low flat(const hg::LowState_ &m) {
  G1Low o{};
  static_assert(std::tuple_size<std::decay_t<decltype(m.motor_state())>>::value == 35, "");
  for (size_t i = 0; i < 35; i++) o.motor[i] = flat(m.motor_state()[i]);
  o.imu = flat(m.imu_state()); copy(o.version, m.version()); o.tick = m.tick();
  o.mode_pr = m.mode_pr(); o.mode_machine = m.mode_machine();
  return o;
}
G1Battery flat(const hg::BmsState_ &m) {
  G1Battery o{};
  copy(o.cell_mv, m.cell_vol()); copy(o.voltage, m.bmsvoltage()); o.current = m.current();
  copy(o.state, m.bmsstate()); copy(o.temperature, m.temperature()); o.cycle = m.cycle();
  o.soc = m.soc(); o.soh = m.soh(); o.version_high = m.version_high(); o.version_low = m.version_low();
  return o;
}
G1Board flat(const hg::MainBoardState_ &m) {
  G1Board o{};
  copy(o.value, m.value()); copy(o.state, m.state()); copy(o.fan, m.fan_state());
  copy(o.temperature, m.temperature());
  return o;
}
G1Hand flat(const hg::HandState_ &m) {
  G1Hand o{};
  // True counts are reported even when they exceed what fits, so it is visible.
  o.n_motor = m.motor_state().size(); o.n_pad = m.press_sensor_state().size();
  for (size_t i = 0; i < std::min<size_t>(8, o.n_motor); i++) o.motor[i] = flat(m.motor_state()[i]);
  for (size_t i = 0; i < std::min<size_t>(12, o.n_pad); i++) copy(o.pressure[i], m.press_sensor_state()[i].pressure());
  copy(o.error, m.error()); o.power_v = m.power_v(); o.power_a = m.power_a();
  return o;
}
G1Odom flat(const go::SportModeState_ &m) {
  G1Odom o{};
  copy(o.position, m.position()); copy(o.velocity, m.velocity()); o.yaw_speed = m.yaw_speed();
  o.body_height = m.body_height(); copy(o.quat, m.imu_state().quaternion()); o.error_code = m.error_code();
  return o;
}

class QueryClient : public unitree::robot::Client {
 public:
  QueryClient(const std::string &service, int32_t api) : Client(service, false), api_(api) {}
  void Init() override { RegistApi(api_); SetTimeout(kQueryTimeoutS); }
  int32_t ask(std::string &reply) { return Call(api_, "{}", reply); }
 private:
  const int32_t api_;
};

std::mutex g_mutex;
G1Callback g_cb = nullptr;
std::vector<std::shared_ptr<void>> g_keep;  // subscriptions live as long as the process
std::unique_ptr<QueryClient> g_clients[3];

template <class Msg> void subscribe(int32_t topic, const char *name, uint32_t min_ms) {
  using clock = std::chrono::steady_clock;
  struct State { uint64_t received = 0; clock::time_point last{}; bool any = false; };
  auto st = std::make_shared<State>();
  auto sub = std::make_shared<unitree::robot::ChannelSubscriber<Msg>>(name);
  const auto min = std::chrono::milliseconds(min_ms);
  // Queue length 1: one worker thread per subscription, so State needs no lock.
  sub->InitChannel([topic, st, min](const void *p) {
    try {
      const auto now = clock::now();
      ++st->received;
      if (st->any && now - st->last < min) return;
      st->any = true; st->last = now;
      const auto o = flat(*static_cast<const Msg *>(p));
      g_cb(topic, &o, st->received);
    } catch (...) {
      // Dropping the sample is safe: the topic then ages and is shown as stale.
    }
  }, 1);
  g_keep.push_back(sub);
}

}  // namespace

int32_t g1_open(const char *iface, G1Callback cb, char *err, size_t len) {
  return guarded(err, len, [&] {
    std::lock_guard<std::mutex> l(g_mutex);
    if (g_cb || !cb) { put(err, len, "already open, or no callback"); return -1; }
    unitree::robot::ChannelFactory::Instance()->Init(0, iface);
    g_cb = cb;
    return 0;
  });
}

int32_t g1_subscribe(int32_t topic, const char *name, uint32_t ms, char *err, size_t len) {
  return guarded(err, len, [&] {
    std::lock_guard<std::mutex> l(g_mutex);
    if (!g_cb) { put(err, len, "not open"); return -1; }
    switch (topic) {
      case G1_LOW: subscribe<hg::LowState_>(topic, name, ms); return 0;
      case G1_BATTERY: subscribe<hg::BmsState_>(topic, name, ms); return 0;
      case G1_BOARD: subscribe<hg::MainBoardState_>(topic, name, ms); return 0;
      case G1_TORSO_IMU: subscribe<hg::IMUState_>(topic, name, ms); return 0;
      case G1_HAND_LEFT:
      case G1_HAND_RIGHT: subscribe<hg::HandState_>(topic, name, ms); return 0;
      case G1_ODOM: subscribe<go::SportModeState_>(topic, name, ms); return 0;
      default: put(err, len, "unknown topic"); return -1;
    }
  });
}

int32_t g1_query(int32_t query, char *reply, size_t reply_len, char *err, size_t len) {
  return guarded(err, len, [&] {
    // The complete list of requests this library can make. All are getters.
    static const struct { const char *service; int32_t api; } kQueries[3] = {
        {"sport", 7001},            // GetFsmId
        {"robot_state", 1003},      // ServiceList
        {"motion_switcher", 1001},  // CheckMode
    };
    if (query < 0 || query >= 3) { put(err, len, "unknown query"); return -1; }
    std::lock_guard<std::mutex> l(g_mutex);
    if (!g_cb) { put(err, len, "not open"); return -1; }
    auto &c = g_clients[query];
    if (!c) {
      auto fresh = std::make_unique<QueryClient>(kQueries[query].service, kQueries[query].api);
      fresh->Init();
      c = std::move(fresh);
    }
    std::string r;
    const int32_t code = c->ask(r);
    if (r.size() >= reply_len) { put(err, len, "reply too long"); return kException; }
    put(reply, reply_len, r);
    return code;
  });
}

int32_t g1_picture(uint8_t *data, size_t cap, size_t *size, char *err, size_t len) {
  return guarded(err, len, [&] {
    // Its own lock: a slow camera must not hold up the questions about the robot.
    static std::mutex lock;
    static std::unique_ptr<unitree::robot::go2::VideoClient> client;
    std::lock_guard<std::mutex> l(lock);
    if (!client) {
      { std::lock_guard<std::mutex> g(g_mutex); if (!g_cb) { put(err, len, "not open"); return -1; } }
      auto fresh = std::make_unique<unitree::robot::go2::VideoClient>();
      fresh->SetTimeout(kQueryTimeoutS);
      fresh->Init();
      client = std::move(fresh);
    }
    std::vector<uint8_t> picture;
    const int32_t code = client->GetImageSample(picture);
    if (code != 0) return code;
    if (picture.size() > cap) { put(err, len, "picture too large"); return kException; }
    std::memcpy(data, picture.data(), picture.size());
    *size = picture.size();
    return 0;
  });
}

size_t g1_sizeof(int32_t topic) {
  switch (topic) {
    case G1_LOW: return sizeof(G1Low);
    case G1_BATTERY: return sizeof(G1Battery);
    case G1_BOARD: return sizeof(G1Board);
    case G1_TORSO_IMU: return sizeof(G1Imu);
    case G1_HAND_LEFT:
    case G1_HAND_RIGHT: return sizeof(G1Hand);
    case G1_ODOM: return sizeof(G1Odom);
    default: return 0;
  }
}
