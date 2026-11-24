#!/usr/bin/env bash
# HTTP parity gate for route group `gradebook` on slot SLOT (default 3).
set -euo pipefail
cd "$(dirname "$0")/../../.."

slot=${SLOT:-3}
db=canvas_test_$slot
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=tmp/gradebook-parity
mkdir -p "$out"

# Seed fixtures
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="$db" \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/gradebook/setup_parity.rb" \
  2>&1 | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | tee "$out/seed.log" \
  | grep '^FIXTURES=' | sed 's/^FIXTURES=//' > "$out/fixtures.json"

rails_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "canvas-test-server-$slot")
rust_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "canvas-rust-test-server-$slot")

python3 rust/scripts/gradebook/http_diff.py "http://$rails_ip:3000" "http://$rust_ip:3000" "$out/fixtures.json" "$db"
