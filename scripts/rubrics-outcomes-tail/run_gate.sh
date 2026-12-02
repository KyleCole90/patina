#!/usr/bin/env bash
# Gate 1 runner for rubrics-outcomes-tail: run_gate.sh NAME
set -uo pipefail
cd "$(dirname "$0")/../../.."
name=$1
SLOT=${SLOT:-1}
mkdir -p /scratch/tmp-w16rot
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-rust/target/w16-rot/canvas-server}
rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}; rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}
d=rust/scripts/rubrics-outcomes-tail
setup=$(docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner $d/${name}_setup.rb" 2>/scratch/tmp-w16rot/gate-$name-setup.err | grep '^{')
[ -n "$setup" ] || { echo "setup failed"; tail -20 /scratch/tmp-w16rot/gate-$name-setup.err; exit 2; }
# Setup wipes the DB; Rails caches default developer key / settings.
docker restart "canvas-test-server-$SLOT" >/dev/null
for i in $(seq 60); do docker exec canvas-lms-web-1 curl -sf "$rails_url/health_check" >/dev/null 2>&1 && break; sleep 1; done
log_before=$(docker logs "canvas-rust-test-server-$SLOT" 2>&1 | wc -l)
out=$(echo "$setup" | docker exec -i canvas-lms-web-1 python3 /usr/src/app/$d/$name.py "$rails_url" "$rust_url")
echo "$out" | grep -v '^IDS'
status=0; echo "$out" | grep -q '^DIFF' && status=1
echo "--- Rust server log summary (since gate start) ---"
docker logs "canvas-rust-test-server-$SLOT" 2>&1 | tail -n +"$((log_before + 1))" | sed 's/\x1b\[[0-9;]*m//g' > /scratch/tmp-w16rot/gate-$name-rust.log
served_rust=$(grep -c 'served="rust"' /scratch/tmp-w16rot/gate-$name-rust.log || true)
served_proxy=$(grep -c 'served="proxy"' /scratch/tmp-w16rot/gate-$name-rust.log || true)
echo "served_rust=$served_rust served_proxy=$served_proxy"
grep 'fallback=' /scratch/tmp-w16rot/gate-$name-rust.log | sed -n 's/.*fallback="\([^"]*\)".*/\1/p' | sort | uniq -c | sort -rn | head -20 || true
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d canvas_test_$SLOT -At -c "$1"; }
. "$d/${name}_rows.sh"
for x in $(echo "$out" | grep '^IDS' | cut -d' ' -f2 | sort -u); do
  side $x $(echo "$out" | grep "^IDS $x " | cut -d' ' -f3-) > /scratch/tmp-w16rot/gate-$name-$x.txt
done
for x in $(echo "$out" | grep '^IDS' | cut -d' ' -f2 | sort -u | grep -vx a); do
  if diff -u /scratch/tmp-w16rot/gate-$name-a.txt /scratch/tmp-w16rot/gate-$name-$x.txt; then
    echo "DB rows a = $x ($(wc -l < /scratch/tmp-w16rot/gate-$name-a.txt) lines)"
  else
    echo "DB rows a != $x"; status=1
  fi
done
exit $status
