#!/usr/bin/env bash
# Run a build command while holding one of $CARGO_SLOTS shared build slots.
#   rust/scripts/cargo-slot.sh nice mise exec rust@stable -- cargo build ...
# Each canvas-web build peaks at 9-12 GB of rustc RSS (measured Dec 2026);
# 6 at once pushed the 128 GB box into heavy zram swap, so the default is 4. The commit
# guard doesn't go through here, so queued commits never wait on workers.
n=${CARGO_SLOTS:-4}
dir=/scratch/cargo/slots
mkdir -p "$dir"
while :; do
  for i in $(seq 1 "$n"); do
    exec 8>"$dir/$i"
    flock -n 8 && exec "$@"
  done
  sleep 5
done
