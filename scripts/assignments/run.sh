#!/usr/bin/env bash
# HTTP parity gate for route group `assignments` (wave 2 + wave 3 endpoints) on slot SLOT (default 8).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-8}
db=canvas_test_$slot
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity
mkdir -p "$out"

rails_runner() {
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=$db \
    "$web" bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 | grep -v -e 'DEPRECATION WARNING' -e 'level=warning'
}

if [[ "${1:-}" != "--no-seed" ]]; then
  rails_runner rust/scripts/serializers-assignments/world.rb | tee "$out/world.log" | grep '^{"users":' >"$out/world.json"
  rails_runner rust/scripts/assignments/setup_writes.rb | tee "$out/writes.log" | grep '^WRITE_FIXTURES=' | sed 's/^WRITE_FIXTURES=//' >"$out/fixtures.json"
fi

rails_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "canvas-test-server-$slot")
rust_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "canvas-rust-test-server-$slot")

echo "=== Wave 2 serializers-assignments HTTP parity ==="
python3 rust/scripts/serializers-assignments/http_diff.py "http://$rails_ip:3000" "http://$rust_ip:3000" "$out/world.json" "$db"

echo "=== Wave 3 assignments HTTP parity (reads + writes) ==="
python3 rust/scripts/assignments/http_diff.py "http://$rails_ip:3000" "http://$rust_ip:3000" "$out/world.json" "$out/fixtures.json" "$db"
