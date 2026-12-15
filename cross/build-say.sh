#!/bin/bash
# Builds tools/g1say for the robot, next to g1core.
set -euo pipefail
G="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
T="$G/vendor/unitree_sdk2/thirdparty"; O="$G/target-robot/aarch64-unknown-linux-gnu/release"
exec docker run --rm -u "$(id -u):$(id -g)" -v "$G:$G" -w "$G" g1fleet-cross:20.04 \
  aarch64-linux-gnu-g++ -std=c++17 -O2 tools/g1say.cpp -o "$O/g1say" \
  -isystem vendor/unitree_sdk2/include -isystem "$T/include" -isystem "$T/include/ddscxx" \
  -Lvendor/unitree_sdk2/lib/aarch64 -L"$T/lib/aarch64" -lunitree_sdk2 -lddscxx -lddsc -lpthread -lrt \
  '-Wl,--disable-new-dtags,-rpath,$ORIGIN/lib'
