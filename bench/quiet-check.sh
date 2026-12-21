#!/usr/bin/env bash
# Refuse (exit 1) unless the host is quiet enough to measure on:
#   - no GitHub Actions job is running (no Runner.Worker process),
#   - no container runs besides the bench ones and the idle dev stack,
#   - 1-minute load average under QUIET_MAX_LOAD (default 2),
#   - host CPU busy under QUIET_MAX_BUSY percent (default 5) over 5 seconds.
# Prints what it saw either way.
set -uo pipefail
source "$(dirname "$0")/lib.sh"
max_load=${QUIET_MAX_LOAD:-2}
max_busy=${QUIET_MAX_BUSY:-5}
# Containers allowed to exist: the bench itself, and the developer's compose
# stack and test servers, which are idle unless a job drives them (and then a
# Runner.Worker or the busy check catches it).
allowed='^(bench-|canvas-lms-|canvas-test-server$|canvas-rust-test-server$)'
# QUIET_ALLOW: extra container names someone else owns and the bench must
# not stop (e.g. an idle spec slot); the busy check still catches their CPU.
for n in ${QUIET_ALLOW:-}; do allowed="$allowed|^$n\$"; done
fail=0

workers=$(pgrep -ax Runner.Worker || true)
if [[ -n "$workers" ]]; then
  echo "FAIL: GitHub Actions jobs running:"; echo "$workers" | sed 's/^/  /'; fail=1
else
  echo "ok: no Runner.Worker process"
fi

others=$(docker ps --format '{{.Names}} {{.Status}}' | grep -v '(Paused)' | awk '{print $1}' | grep -Ev "$allowed" | while read -r n; do
  docker ps --filter "name=^$n\$" --format '{{.Names}}\t{{.Image}}\t{{.Status}}'; done)
if [[ -n "$others" ]]; then
  echo "FAIL: other containers running (CI jobs or stray work):"; echo "$others" | sed 's/^/  /'; fail=1
else
  echo "ok: only bench and dev-stack containers"
fi

load1=$(cut -d' ' -f1 /proc/loadavg)
if awk -v l="$load1" -v m="$max_load" 'BEGIN{exit !(l < m)}'; then
  echo "ok: load average $(cut -d' ' -f1-3 /proc/loadavg)"
else
  echo "FAIL: load average $(cut -d' ' -f1-3 /proc/loadavg) (1-min must be < $max_load)"; fail=1
fi

read -r _ a1 b1 c1 d1 e1 f1 g1 h1 _ </proc/stat
sleep 5
read -r _ a2 b2 c2 d2 e2 f2 g2 h2 _ </proc/stat
busy=$(( (a2+b2+c2+f2+g2+h2) - (a1+b1+c1+f1+g1+h1) ))
total=$(( busy + (d2+e2) - (d1+e1) ))
pct=$(awk -v b="$busy" -v t="$total" 'BEGIN{printf "%.1f", 100*b/t}')
if awk -v p="$pct" -v m="$max_busy" 'BEGIN{exit !(p < m)}'; then
  echo "ok: host CPU ${pct}% busy over 5s"
else
  echo "FAIL: host CPU ${pct}% busy over 5s (must be < ${max_busy}%)"; fail=1
fi

if (( fail )); then echo "NOT QUIET"; exit 1; fi
echo "QUIET"
