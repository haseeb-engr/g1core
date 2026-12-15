# Cross-build for the robot: Ubuntu 20.04 matches its C and C++ libraries.
FROM ubuntu:20.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    gcc g++ gcc-aarch64-linux-gnu g++-aarch64-linux-gnu libc6-dev ca-certificates git file \
 && rm -rf /var/lib/apt/lists/*
