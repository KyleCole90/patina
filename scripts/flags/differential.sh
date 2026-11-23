#!/usr/bin/env bash
# Feature-flag differential: Rails builds random contexts and flags in
# canvas_test and records its answers; the Rust evaluator must match each.
# Empties canvas_test before and after, so run it only when no spec run is
# using the database. Usage: rust/scripts/flags/differential.sh [SEED...]
set -euo pipefail
cd "$(dirname "$0")/../../.."
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
pg=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/flags/fixture.rb $*" 2>&1 | grep -v DEPRECATION || true; }
trap 'runner clean' EXIT
mkdir -p rust/target/flags
for seed in "${@:-1}"; do
  runner eval rust/target/flags/eval-$seed.json "$seed"
  (cd rust && FLAGS_FIXTURE="$PWD/../rust/target/flags/eval-$seed.json" \
    DATABASE_URL="postgres://postgres:${POSTGRES_PASSWORD:-sekret}@$pg:5432/canvas_test" \
    cargo test -q -p canvas-flags --test eval -- --nocapture 2>&1 | grep -E "match|mismatch|panicked|^  |Account|Course|User" | head -60)
done
