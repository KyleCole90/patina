#!/usr/bin/env bash
# Run a build command while holding one of $CARGO_SLOTS shared build slots.
#   rust/scripts/cargo-slot.sh nice mise exec rust@stable -- cargo build ...
# Each canvas-web build takes about 4 GB. In wave 12, 16 builds at once used
# 66 GB, and the machine thrashed through 120 GB of zram swap. The commit
# guard doesn't go through here, so queued commits never wait on workers.
n=${CARGO_SLOTS:-6}
dir=/scratch/cargo/slots
mkdir -p "$dir"
while :; do
  for i in $(seq 1 "$n"); do
    exec 8>"$dir/$i"
    flock -n 8 && exec "$@"
  done
  sleep 5
done
