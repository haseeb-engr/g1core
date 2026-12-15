#!/bin/bash
# Runs cargo for the robot (aarch64, Ubuntu 20.04) inside the build container.
# Usage: cross/build.sh <cargo arguments>, e.g. cross/build.sh build --release -p g1core
set -euo pipefail
G="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec # Keep the builder's own folder names out of the program.
flags="--remap-path-prefix=$G=/g1core --remap-path-prefix=$HOME=/home"
docker run -e RUSTFLAGS="$flags" -e CFLAGS="-ffile-prefix-map=$G=/g1core" -e CXXFLAGS="-ffile-prefix-map=$G=/g1core" --rm -u "$(id -u):$(id -g)" -v "$G:$G" -w "$G" \
  -e HOME=/tmp -e RUSTUP_HOME="$G/.toolchain/rustup" -e CARGO_HOME="$G/.toolchain/cargo" \
  -e CARGO_TARGET_DIR="$G/target-robot" -e UNITREE_SDK2_PATH="$G/vendor/unitree_sdk2" \
  -e CARGO_BUILD_TARGET=aarch64-unknown-linux-gnu \
  -e CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-g++ \
  -e CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \
  -e CXX_aarch64_unknown_linux_gnu=aarch64-linux-gnu-g++ \
  g1fleet-cross:20.04 "$G/.toolchain/cargo/bin/cargo" "$@"
