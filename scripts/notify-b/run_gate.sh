#!/usr/bin/env bash
# Gate 1 runner: run_gate.sh NAME
#   NAME_setup.rb seeds twin fixtures (side a for Rails, b for Rust) and prints one JSON line;
#   NAME.py sends each case to both servers, compares responses, prints "IDS a <args>" / "IDS b <args>";
#   NAME_rows.sh defines side() printing the DB rows for one side's IDS args, normalized.
set -uo pipefail
src=$(cd "$(dirname "$0")" && pwd)
# the web container mounts the shared checkout: stage the scripts under its ignored target dir
cd "${CANVAS_ROOT:-/home/kyle/dev/canvas-lms}"
mkdir -p rust/target/notify-b/gate && cp "$src"/* rust/target/notify-b/gate/
name=$1
SLOT=${SLOT:-12}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/notify-b/canvas-server}
rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}; rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}
d=rust/target/notify-b/gate
setup=$(docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/${name}_setup.rb" 2>/tmp/gate-$name-setup.err | grep '^{')
[ -n "$setup" ] || { echo "setup failed"; tail -5 /tmp/gate-$name-setup.err; exit 2; }
# the setup wipes the DB; Rails caches the default developer key
docker restart "canvas-test-server-$SLOT" >/dev/null
for i in $(seq 60); do curl -sf "$rails_url/health_check" >/dev/null && break; sleep 3; done
since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
out=$(echo "$setup" | docker exec -i canvas-lms-web-1 python3 /usr/src/app/$d/$name.py "$rails_url" "$rust_url")
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
. "$d/${name}_rows.sh"
a=$(echo "$out" | grep '^IDS a' | cut -d' ' -f3-); b=$(echo "$out" | grep '^IDS b' | cut -d' ' -f3-)
side a $a > /tmp/gate-$name-a.txt; side b $b > /tmp/gate-$name-b.txt
if diff /tmp/gate-$name-a.txt /tmp/gate-$name-b.txt; then echo "DB rows identical ($(wc -l < /tmp/gate-$name-a.txt) lines)"; else echo "DB rows DIFF"; status=1; fi
if declare -F heap_order >/dev/null; then
  for sd in a b; do
    h=$(heap_order $sd); m=$(echo "$h" | sed -n 1p); u=$(echo "$h" | sed -n 2p)
    if [ "$m" = "$u" ]; then echo "heap order $sd: messages follow users ($m)"; else echo "heap order $sd DIFF: messages $m, users $u"; status=1; fi
  done
fi
# who served side b (the Rust server's own log, as rust/scripts/served.py reads it)
log=$(docker logs --since "$since" "canvas-rust-test-server-$SLOT" 2>&1 | sed 's/\x1b\[[0-9;]*m//g')
echo "$log" | grep -o 'served="[a-z]*" method=[A-Z]* path="[^"]*"' | sed -E 's/[0-9]+/N/g' | sort | uniq -c
echo "$log" | grep -o 'fallback="[^"]*"' | sort | uniq -c
exit $status
