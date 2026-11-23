#!/usr/bin/env bash
# Byte-differential gate for extended submission serializers on slot SLOT (default 12).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-12}
db=canvas_test_$slot
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/submissions-serializers
mkdir -p "$out/cases"

rails() {
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) \
    -e CANVAS_DATABASE_TEST=$db -e OUT="/usr/src/app/$out/cases" \
    "$web" bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 \
    | grep -v -e 'DEPRECATION WARNING' -e 'level=warning'
}

if [[ "${1:-}" != "--no-seed" ]]; then
  rails rust/scripts/submissions/serializer_world.rb | tee "$out/world.log" | grep '^{"course":' >"$out/world.json"
fi
rails rust/scripts/submissions/serializer_record.rb

ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
password=$(docker exec canvas-lms-postgres-1 printenv POSTGRES_PASSWORD)
export CANVAS_SUBMISSIONS_SER_DATABASE_URL="postgres://postgres:$password@$ip:5432/$db"
export CANVAS_SUBMISSIONS_SER_CASES="$PWD/$out/cases"

cd rust
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/scratch/cargo/submissions} mise exec rust@stable -- \
  cargo test -q -p canvas-serializers --test differential_submissions -- --nocapture --test-threads=1
