#!/bin/bash
# Says that g1core has started, once live data of the robot arrives.
# Usage: announce.sh INTERFACE FILE.wav
cd "$(dirname "$0")" || exit 1
for _ in $(seq 60); do
  if curl -s -m 3 http://127.0.0.1:8700/v1/topics/joints | grep -q '"fresh":true' && ./g1say "$1" --play "$2"; then
    echo "$(date '+%F %T') played: $2"
    exit 0
  fi
  sleep 5
done
echo "$(date '+%F %T') gave up: no live data, or the robot's voice did not answer"
exit 1
