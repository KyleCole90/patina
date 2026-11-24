#!/usr/bin/env bash
set -euo pipefail

# Gate 1 HTTP parity runner for route group `speedgrader`.
# Truncates & seeds canvas_test_8 cleanly with setup.rb, runs API + JSON + write +
# identity-hiding parity (with avatars enabled), then clears allowed_services &
# subaccount associations so Shell::load serves HTML in Rust and runs full HTML parity.

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
OUT_DIR="/scratch/sg-parity"
mkdir -p "$OUT_DIR"

RAILS_IP=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-test-server-8)
RUST_IP=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-rust-test-server-8)
export RAILS_URL="${RAILS_URL:-http://${RAILS_IP}:3000}"
export RUST_URL="${RUST_URL:-http://${RUST_IP}:3000}"
echo "RAILS_URL=$RAILS_URL  RUST_URL=$RUST_URL"

echo "=== Truncating & seeding canvas_test_8 fixtures ==="
docker compose exec -T postgres psql -U postgres -d canvas_test_8 -q -c "
DO \$\$ DECLARE tbls text;
BEGIN
  SELECT string_agg('public.' || quote_ident(tablename), ', ') INTO tbls
  FROM pg_tables
  WHERE schemaname = 'public'
    AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards','roles','versions');
  IF tbls IS NOT NULL THEN
    EXECUTE 'TRUNCATE TABLE ' || tbls || ' RESTART IDENTITY CASCADE';
  END IF;
END \$\$;
"

docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e CANVAS_DATABASE_TEST=canvas_test_8 \
  canvas-lms-web-1 bundle exec rails runner - < "$SCRIPT_DIR/setup.rb" \
  | tee "$OUT_DIR/setup.out"
sed -n 's/^SPEEDGRADER_FIXTURES=//p' "$OUT_DIR/setup.out" | tail -n 1 > "$OUT_DIR/fixtures.json"

echo "=== Running API, JSON, Write, and Identity-Hiding parity ==="
python3 "$SCRIPT_DIR/http_diff.py" api

echo "=== Preparing root-account state for Rust Shell::load HTML parity ==="
docker compose exec -T postgres psql -U postgres -d canvas_test_8 -q -c "
UPDATE accounts SET allowed_services = NULL;
UPDATE users SET preferences = NULL;
DELETE FROM user_preference_values;
UPDATE courses SET account_id = root_account_id;
DELETE FROM course_account_associations WHERE depth > 0 OR account_id <> (SELECT root_account_id FROM courses WHERE id = course_id);
DELETE FROM user_account_associations WHERE account_id IN (SELECT id FROM accounts WHERE parent_account_id IS NOT NULL);
"

echo "=== Running SpeedGrader HTML parity ==="
python3 "$SCRIPT_DIR/http_diff.py" html
