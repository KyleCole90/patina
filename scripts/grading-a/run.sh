#!/usr/bin/env bash
# Gate 1 for grading-a: run.sh CASESET. Starts slot SLOT's servers (servers.sh),
# seeds with seed.rb, and compares HTTP + DB rows (courses-a's diff.py).
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
SLOT=${SLOT:-13}
"$d/servers.sh" >/dev/null
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
rails=canvas-test-server-$SLOT
seed="docker exec -i -e DISABLE_SPRING=1 $rails bundle exec rails runner - < '$d/seed.rb'"
python3 -B "$d/gate.py" "$1" "http://$(ip $rails):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "$seed" "canvas_test_$SLOT" "$rails"
