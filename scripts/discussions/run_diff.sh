#!/usr/bin/env bash
# Ruby-vs-Rust byte differential for discussion topic, entry, and external_feed
# serializers on slot SLOT (default 10).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-10}
db=canvas_test_$slot
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/discussions-diff
mkdir -p "$out/cases"
rails() {
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=$db \
    -e OUT="/usr/src/app/$out/cases" ${SERIALIZER_SEED:+-e SERIALIZER_SEED=$SERIALIZER_SEED} \
    "$web" bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 | grep -v -e 'DEPRECATION WARNING' -e 'level=warning'
}
if [[ "${1:-}" != "--no-seed" ]]; then
  rails rust/scripts/discussions/world.rb | tee "$out/world.log" | grep '^{"course":' >"$out/world.json"
fi
rails rust/scripts/discussions/record.rb
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
password=$(docker exec canvas-lms-postgres-1 printenv POSTGRES_PASSWORD)
export CANVAS_SERIALIZERS_DISC_DATABASE_URL=postgres://postgres:$password@$ip:5432/$db
export CANVAS_SERIALIZERS_DISC_CASES=$PWD/$out/cases
cd rust
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/scratch/cargo/discussions} mise exec rust@stable -- \
  cargo test -q -p canvas-serializers --test differential_discussions -- --nocapture --test-threads=1
