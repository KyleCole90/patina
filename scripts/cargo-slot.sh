#!/usr/bin/env bash
# Run a build command while holding one of $CARGO_SLOTS shared build slots.
#   rust/scripts/cargo-slot.sh nice mise exec rust@stable -- cargo build ...
# Each canvas-web build peaks at 9-12 GB of rustc RSS (measured Dec 2026);
# 6 at once pushed the 128 GB box into heavy zram swap, so the default is 4. The commit
# guard doesn't go through here, so queued commits never wait on workers.
# Waiters queue first-come first-served: with 17 workers polling at random,
# one build waited past the 2-hour tool limit without ever getting a slot.
# Every build appends its queue wait, build time and exit to
# $dir/timing.log, so waits and build times are measured, not guessed.
n=${CARGO_SLOTS:-4}
dir=/scratch/cargo/slots
q=$dir/queue
mkdir -p "$q"
queued=$(date +%s)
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
      if flock -n 8; then
        rm -f "$ticket"; trap - EXIT
        start=$(date +%s)
        "$@"; rc=$?
        printf '%s wait=%ss build=%ss exit=%s slot=%s target=%s\n' \
          "$(date -u +%FT%TZ)" $((start - queued)) $(($(date +%s) - start)) \
          "$rc" "$i" "${CARGO_TARGET_DIR:-?}" >>"$dir/timing.log"
        exit "$rc"
      fi
    done
  fi
  sleep 5
done
