# source me: slot env for w24-grading gate scripts (run from the shared checkout)
SLOT=${SLOT:-7}
cd "$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --path-format=absolute --git-common-dir)/.."
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
# PV5=1: a slot-only config/pv5.yml pointing at the pv5-fake-7 container
if [[ "${PV5:-0}" == "1" ]]; then
  pv5="-v $(dirname "${BASH_SOURCE[0]}")/pv5.yml:/usr/src/app/config/pv5.yml:ro"
  CANVAS_TEST_SERVER_ARGS="$CANVAS_TEST_SERVER_ARGS $pv5"
  CANVAS_RUST_SERVER_ARGS="$CANVAS_RUST_SERVER_ARGS $pv5"
fi
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w24-grading/x86_64-unknown-linux-musl/gate/canvas-server}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
