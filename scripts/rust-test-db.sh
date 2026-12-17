#!/usr/bin/env bash
# Create canvas_rust_test, an empty migrated test database for the Rust
# crates' DB tests, so they never touch a DB specs are using. Uses
# canvas-migrate (no Rails db:test:prepare needed). Safe to rerun; `--reset`
# drops and recreates the database. Prints the value to export for `cargo test`.
# Reaches Postgres at its compose-network IP from the host.
set -euo pipefail
cd "$(dirname "$0")/../.."
pg=canvas-lms-postgres-1
db=canvas_rust_test
psql() { docker exec -i "$pg" psql -U postgres -v ON_ERROR_STOP=1 -q "$@"; }
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$pg")
password=$(docker exec "$pg" printenv POSTGRES_PASSWORD)
url="postgres://postgres:$password@$ip:5432/$db"

migrate_bin() {
  if [[ -n ${CANVAS_MIGRATE_BIN:-} && -x $CANVAS_MIGRATE_BIN ]]; then
    echo "$CANVAS_MIGRATE_BIN"; return
  fi
  local profile=${CANVAS_BUILD_PROFILE:-gate}
  local candidate="${CARGO_TARGET_DIR:-rust/target}/x86_64-unknown-linux-musl/$profile/canvas-migrate"
  if [[ ! -x $candidate ]]; then
    (cd rust && CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
      scripts/cargo-slot.sh nice mise exec rust@stable -- \
      cargo build --quiet --profile "$profile" --target x86_64-unknown-linux-musl -p canvas-migrate)
  fi
  echo "$candidate"
}

[[ "${1:-}" == "--reset" ]] && psql -c "DROP DATABASE IF EXISTS $db WITH (FORCE)" >/dev/null
if ! psql -Atc "SELECT 1 FROM pg_database WHERE datname = '$db'" | grep -q 1; then
  psql -c "CREATE DATABASE $db" >/dev/null
  DATABASE_URL="$url" "$(migrate_bin)" test all >/dev/null
fi

echo "CANVAS_RUST_TEST_DATABASE_URL=$url"
