#!/usr/bin/env bash
# Gate 1 runner: run_gate.sh NAME
#   NAME_setup.rb seeds twin fixtures (side a for Rails, b for Rust) and prints one JSON line;
#   NAME.py sends each case to both servers, compares responses, prints "IDS a <args>" / "IDS b <args>";
#   NAME_rows.sh defines side() printing the DB rows for one side's IDS args, normalized.
set -uo pipefail
cd "$(dirname "$0")/../../.."
name=$1
SLOT=${SLOT:-3}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w16-discussions-a/canvas-server}
rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
if [ -n "${RAILS_ONLY:-}" ]; then rust_env=$rails_env; else rust_env=$(rust/scripts/rust-test-server.sh | tail -1); fi
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}; rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}
# the parity script runs on the host (served.py reads docker logs): use container IPs
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
host_url() { local h=${1#http://}; h=${h%%:*}; echo "${1/$h/$(ip "$h")}"; }
rails_url=$(host_url "$rails_url"); rust_url=$(host_url "$rust_url")
d=rust/scripts/discussions-a
setup=$(docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/${name}_setup.rb" 2>/scratch/tmp-da/gate-$name-setup.err | grep '^{')
[ -n "$setup" ] || { echo "setup failed"; tail -5 /scratch/tmp-da/gate-$name-setup.err; exit 2; }
# the setup wipes the DB; Rails caches the default developer key
docker restart "canvas-test-server-$SLOT" >/dev/null
for i in $(seq 60); do curl -sf "$rails_url/health_check" >/dev/null && break; sleep 3; done
out=$(echo "$setup" | CANVAS_RUST_SERVER_NAME=$CANVAS_RUST_SERVER_NAME python3 $d/$name.py "$rails_url" "$rust_url" ${VERBOSE:+-v})
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
. "$d/${name}_rows.sh"
a=$(echo "$out" | grep '^IDS a' | cut -d' ' -f3-); b=$(echo "$out" | grep '^IDS b' | cut -d' ' -f3-)
side a $a > /scratch/tmp-da/gate-$name-a.txt; side b $b > /scratch/tmp-da/gate-$name-b.txt
if diff /scratch/tmp-da/gate-$name-a.txt /scratch/tmp-da/gate-$name-b.txt; then echo "DB rows identical ($(wc -l < /scratch/tmp-da/gate-$name-a.txt) lines)"; else echo "DB rows DIFF"; status=1; fi
exit $status
