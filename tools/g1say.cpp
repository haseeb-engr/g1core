// SPDX-License-Identifier: Apache-2.0
// Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
// Makes the robot say one sentence with its built-in English voice, or play a
// WAV file (16 kHz, 16 bit, mono, at most 10 s).
// Separate from g1core on purpose: g1core itself only reads.
// Usage: g1say INTERFACE TEXT | --volume | --play FILE.wav
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <ctime>
#include <fstream>
#include <iterator>
#include <string>
#include <vector>
#include <unitree/robot/channel/channel_factory.hpp>
#include <unitree/robot/g1/audio/g1_audio_client.hpp>

// The samples of a WAV file; empty if the robot could not play it.
static std::vector<uint8_t> samples(const char *path) {
  std::ifstream in(path, std::ios::binary);
  std::vector<uint8_t> f((std::istreambuf_iterator<char>(in)), {});
  auto u16 = [&](size_t i) { return f[i] | f[i + 1] << 8; };
  auto u32 = [&](size_t i) { return uint32_t(u16(i)) | uint32_t(u16(i + 2)) << 16; };
  bool right = f.size() > 44 && !std::memcmp(&f[0], "RIFF", 4) && !std::memcmp(&f[8], "WAVEfmt ", 8) &&
               u16(20) == 1 && u16(22) == 1 && u32(24) == 16000 && u16(34) == 16 &&
               !std::memcmp(&f[36], "data", 4) && u32(40) <= f.size() - 44 && u32(40) <= 320000;
  if (!right) return {};
  return {f.begin() + 44, f.begin() + 44 + u32(40)};
}

int main(int argc, char **argv) {
  bool play = argc == 4 && std::string(argv[2]) == "--play";
  if (argc != 3 && !play) {
    std::fprintf(stderr, "usage: g1say INTERFACE TEXT | --volume | --play FILE.wav\n");
    return 2;
  }
  std::vector<uint8_t> pcm;
  if (play && (pcm = samples(argv[3])).empty()) {
    std::fprintf(stderr, "%s is not a WAV file with 16 kHz, 16 bit, mono, up to 10 s\n", argv[3]);
    return 2;
  }
  try {
    unitree::robot::ChannelFactory::Instance()->Init(0, argv[1]);
    unitree::robot::g1::AudioClient audio;
    audio.Init();
    audio.SetTimeout(5.0f);
    int32_t ret;
    if (play) {
      // Clears what an earlier program left. Never after the sound: it cuts off the end.
      audio.PlayStop("g1core");
      ret = audio.PlayStream("g1core", std::to_string(time(nullptr)), pcm);
    } else if (std::string(argv[2]) == "--volume") {
      uint8_t v = 0;
      ret = audio.GetVolume(v);
      if (ret == 0) std::printf("%d\n", v);
    } else {
      ret = audio.TtsMaker(argv[2], 1);
    }
    if (ret != 0) std::fprintf(stderr, "the robot answered with error %d\n", ret);
    return ret == 0 ? 0 : 1;
  } catch (const std::exception &e) {
    std::fprintf(stderr, "%s\n", e.what());
    return 1;
  }
}
