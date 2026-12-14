# source me: slot env for w25-other gate scripts (run from the shared checkout)
SLOT=${SLOT:-16}
cd "$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --path-format=absolute --git-common-dir)/.."
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
# the gate CA (fakes.sh) joins the system bundle for Ruby's and Rust's verified TLS
fakes="-v /scratch/wave25/other/fakes/bundle.crt:/etc/w25o-bundle.crt:ro -e SSL_CERT_FILE=/etc/w25o-bundle.crt"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env $fakes -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env $fakes -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w25-other/x86_64-unknown-linux-musl/gate/canvas-server}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' "$1" | tr ' ' '\n' | grep -v '^198\.18\.' | head -1; }
