#!/usr/bin/env bash
# Run a build command while holding one of $CARGO_SLOTS shared build slots.
#   rust/scripts/cargo-slot.sh nice mise exec rust@stable -- cargo build ...
# Each canvas-web build peaks at 9-12 GB of rustc RSS (measured Dec 2026);
# 6 at once pushed the 128 GB box into heavy zram swap, so the default is 4. The commit
# guard doesn't go through here, so queued commits never wait on workers.
# Waiters queue first-come first-served: with 17 workers polling at random,
# one build waited past the 2-hour tool limit without ever getting a slot.
n=${CARGO_SLOTS:-4}
dir=/scratch/cargo/slots
q=$dir/queue
mkdir -p "$q"
ticket=$q/$(date +%s%N).$$
: >"$ticket"
trap 'rm -f "$ticket"' EXIT
while :; do
  first=
  for t in "$q"/*; do
    kill -0 "${t##*.}" 2>/dev/null && { first=$t; break; }
    rm -f "$t"
  done
  if [ "$first" = "$ticket" ]; then
    for i in $(seq 1 "$n"); do
      exec 8>"$dir/$i"
      flock -n 8 && { rm -f "$ticket"; trap - EXIT; exec "$@"; }
    done
  fi
  sleep 5
done
