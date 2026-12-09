#!/usr/bin/env bash
# Gate 1 for w20-submissions: run.sh CASESET (SLOT=7 by default)
# Starts the slot's Rails and Rust servers (Rails only with RAILS_ONLY=1),
# seeds the DB, and compares HTTP + full DB diffs for CASESET.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
source "$d/env.sh"
/home/kyle/dev/canvas-lms/rust/scripts/rails-test-server.sh >/dev/null
[[ "${RAILS_ONLY:-0}" == "1" ]] || /home/kyle/dev/canvas-lms/rust/scripts/rust-test-server.sh >/dev/null
seed="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/${SEED:-seed.rb}'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
[[ "${RAILS_ONLY:-0}" == "1" ]] || rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
