#!/usr/bin/env bash
# Gate 1 for w22 pages-k5 (slot 16): run.sh CASESET [SEED]
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-16}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w22-pages-k5/x86_64-unknown-linux-musl/gate/canvas-server}
extra="-e EXTRA23=$1"
if [[ "$1" == wiki23 || "$1" == duration ]]; then extra="-e WIKI23=1"; fi
if [[ "$1" == context23 || "$1" == profiles ]]; then extra="-e CONTEXT23=$1"; fi
if [[ "$1" == templates ]]; then
  # Disabled definitions cannot be overridden in the DB. Give just these
  # two containers a copy with overridable definitions for the CRUD gate.
  extra="-e TEMPLATES=1"
  flags=$(mktemp -d)
  chmod 755 "$flags"
  cp config/feature_flags/*.yml "$flags/"
  sed -i '/^block_\(template_\)\?editor:$/,/^$/s/state: disabled/state: allowed/' "$flags/rich_content_experience_release_flags.yml"
  mount="-v $flags:/usr/src/app/config/feature_flags:ro"
  CANVAS_TEST_SERVER_ARGS+=" $mount"
  CANVAS_RUST_SERVER_ARGS+=" $mount"
  rust/scripts/rails-test-server.sh --stop
  trap 'rust/scripts/rails-test-server.sh --stop; rust/scripts/rust-test-server.sh --stop; rm -rf "$flags"' EXIT
fi
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh >/dev/null
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="docker exec -i $extra -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$d/${2:-seed.rb}'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/diff.py" "$1" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
