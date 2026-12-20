#!/usr/bin/env bash
# Rendered-page parity on a slot: reseeds canvas_test_<SLOT> with seed.rb
# through the slot's Rails server, then runs pages.py against the slot's
# Rails and Rust servers (both already running on that DB, as
# both-modes.sh SLOT=n starts them). Extra args go to pages.py (-v, -k, --md).
# Usage: SLOT=15 rust/scripts/http-diff-html/run.sh [--md out.md]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
slot=${SLOT:?set SLOT to your slot}
rails=canvas-test-server-$slot
rust=canvas-rust-test-server-$slot
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed=${SEED_JSON:-/tmp/http-diff-html-seed-$slot.json}
docker cp "$here/seed.rb" "$rails:/tmp/http-diff-html-seed.rb"
docker exec -e LAYOUT_VARIANT -e RAILS_ENV=test -e DISABLE_SPRING=1 "$rails" \
  bash -c 'cd /usr/src/app && bin/rails runner /tmp/http-diff-html-seed.rb' 2>/dev/null | grep '^{' | tail -1 > "$seed"
python3 "$here/pages.py" "http://$(ip "$rails"):3000" "http://$(ip "$rust"):3000" "$seed" "$@"
