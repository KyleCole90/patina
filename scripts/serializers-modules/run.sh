#!/usr/bin/env bash
# Differential gate for module_json and module_item_json on slot SLOT (default 11).
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
db=canvas_test_$slot
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/serializers-modules
mkdir -p "$out/cases"
rails() {
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=$db \
    -e OUT="/usr/src/app/$out/cases" ${SERIALIZER_SEED:+-e SERIALIZER_SEED=$SERIALIZER_SEED} \
    "$web" bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 | grep -v -e 'DEPRECATION WARNING' -e 'level=warning'
}
if [[ "${1:-}" != "--no-seed" ]]; then
  rails rust/scripts/serializers-modules/world.rb | tee "$out/world.log" | grep '^{"users":' >"$out/world.json"
fi
rails rust/scripts/serializers-modules/record.rb
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
password=$(docker exec canvas-lms-postgres-1 printenv POSTGRES_PASSWORD)
export CANVAS_SERIALIZERS_MOD_DATABASE_URL=postgres://postgres:$password@$ip:5432/$db
export CANVAS_SERIALIZERS_MOD_CASES=$PWD/$out/cases
cd rust
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/scratch/cargo/modules} mise exec rust@stable -- \
  cargo test -q -p canvas-serializers --test differential_modules -- --nocapture --test-threads=1
