#!/usr/bin/env bash
# Differential gate for the API serializers. Builds the seeded world in slot
# SLOT's DB (default 4; this empties it, so run it only when no spec run uses
# the slot), records Ruby's JSON for every case (record.rb, cases/*.rb) into
# rust/target/serializers/cases/<kind>.jsonl, then runs the Rust test that rebuilds
# each case and compares bytes. `run.sh --no-seed` reuses the world;
# KINDS=user (or '{user,section}') records only
# those cases/*.rb files; the other kinds' recordings stay.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-4}
db=canvas_test_$slot
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/serializers
mkdir -p "$out/cases"
rails() {
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=$db \
    -e OUT="/usr/src/app/$out/cases" -e KINDS="${KINDS:-*}" ${SERIALIZER_SEED:+-e SERIALIZER_SEED=$SERIALIZER_SEED} \
    "$web" bash -c "cd /usr/src/app && bin/rails runner $1" 2>&1 | grep -v -e 'DEPRECATION WARNING' -e 'level=warning'
}
if [[ "${1:-}" != "--no-seed" ]]; then
  rails rust/scripts/serializers/world.rb | tee "$out/world.log" | grep '^{' >"$out/world.json"
fi
rails rust/scripts/serializers/record.rb
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
password=$(docker exec canvas-lms-postgres-1 printenv POSTGRES_PASSWORD)
export CANVAS_SERIALIZERS_DATABASE_URL=postgres://postgres:$password@$ip:5432/$db
export CANVAS_SERIALIZERS_CASES=$PWD/$out/cases
cd rust
CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/scratch/cargo/serializers} mise exec rust@stable -- \
  cargo test -q -p canvas-serializers --test differential -- --nocapture --test-threads=1
