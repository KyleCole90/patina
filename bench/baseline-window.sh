#!/usr/bin/env bash
# The quiet-machine window for a baseline run.
#   baseline-window.sh <pwfile> stop          wait for CI jobs to end, stop the Actions runners
#   baseline-window.sh <pwfile> sweep         short Puma worker sweep (smoke runs, not measurements)
#   baseline-window.sh <pwfile> full <W> <t>  full protocol with W workers as target t, then start runners
#   baseline-window.sh <pwfile> start         start the runners again
# `full` always starts the runners again on exit, even if it fails.
set -uo pipefail
cd "$(dirname "$0")/../.."
pw=$1 mode=$2
units=$(systemctl list-units --all --plain --no-legend 'actions.runner.*' | awk '{print $1}')
sudo_() { sudo -S -p '' "$@" <"$pw"; }
start_runners() {
  for u in $units; do sudo_ systemctl start "$u"; done
  systemctl list-units --all --plain --no-legend 'actions.runner.*' | awk '{print $1, $3, $4}'
}

case $mode in
stop)
  for i in $(seq 1 60); do pgrep -x Runner.Worker >/dev/null || break; echo "waiting for a CI job to finish ($i)"; sleep 30; done
  for u in $units; do sudo_ systemctl stop "$u"; done
  systemctl list-units --all --plain --no-legend 'actions.runner.*' | awk '{print $1, $3, $4}'
  ;;
sweep)
  for w in 12 24 36; do
    echo "== sweep workers=$w (smoke, not a measurement)"
    PUMA_WORKERS=$w rust/bench/rails.sh >/dev/null || exit 1
    BENCH_SMOKE=1 LEVELS="32 128" rust/bench/run.sh "rails-sweep-w$w" http://bench-server:3000 | tail -4
  done
  ;;
full)
  trap start_runners EXIT
  # run.sh enforces the quiet check itself (after its own restore and boot);
  # wait here until the host is quiet so it doesn't refuse, and sample host
  # load for the whole run so outside interference is visible afterwards.
  PUMA_WORKERS=$3 rust/bench/rails.sh >/dev/null || exit 1
  for i in $(seq 1 90); do rust/bench/quiet-check.sh >/dev/null 2>&1 && break; echo "waiting for quiet ($i)"; sleep 60; done
  mkdir -p "rust/bench/results/$4"
  vmstat -t 10 >"rust/bench/results/$4/host-vmstat-$(date -u +%Y%m%dT%H%M%SZ).txt" &
  vm=$!
  PUMA_WORKERS=$3 rust/bench/run.sh "$4" http://bench-server:3000
  kill $vm
  ;;
start) start_runners ;;
esac
