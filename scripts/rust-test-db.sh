#!/usr/bin/env bash
# Create canvas_rust_test, an empty copy of the canvas_test schema for the
# Rust crates' DB tests, so they never touch a DB specs are using. Safe to
# rerun; `--reset` reloads the schema. Prints the value to export for
# `cargo test`. Reaches Postgres at its compose-network IP from the host.
set -euo pipefail
pg=canvas-lms-postgres-1
db=canvas_rust_test
psql() { docker exec -i "$pg" psql -U postgres -v ON_ERROR_STOP=1 -q "$@"; }

[[ "${1:-}" == "--reset" ]] && psql -c "DROP DATABASE IF EXISTS $db" >/dev/null
if ! psql -Atc "SELECT 1 FROM pg_database WHERE datname = '$db'" | grep -q 1; then
  psql -c "CREATE DATABASE $db" >/dev/null
  docker exec "$pg" pg_dump -U postgres --schema-only canvas_test | psql -1 -d "$db" >/dev/null  # one transaction: one WAL sync, not thousands
fi

ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$pg")
password=$(docker exec "$pg" printenv POSTGRES_PASSWORD)
echo "CANVAS_RUST_TEST_DATABASE_URL=postgres://postgres:$password@$ip:5432/$db"
