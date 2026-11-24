#!/usr/bin/env bash
# Bidirectional signed-message differential between Rails and Rust:
# - Rust signs LTI 1.1 OAuth 1.0a POST launches -> Rails IMS::LTI::Services::MessageAuthenticator verifies
# - Rails signs LTI 2 client_assertion -> Rust /authorize mints AccessToken JWT -> Rails validates
# - Rails mints LTI 2 AccessToken JWT -> Rust verifies & rejects tampered
# - Rails signs OAuth 1.0a + oauth_body_hash + AnalyticsService token -> Rust verifies & rejects tamper/replay
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-4}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"

rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}

vectors=/tmp/lti-rust-oauth-vectors-$SLOT.json
setup_json=/tmp/lti-crypto-setup-$SLOT.json

LTI_OAUTH_VECTORS_OUT="$vectors" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/scratch/cargo/lti}" \
  mise exec rust@stable -- cargo test --quiet --manifest-path rust/Cargo.toml -p canvas-web --lib dump_oauth1_vectors_for_diff

docker compose exec -T redis redis-cli -n $((SLOT + 1)) FLUSHDB >/dev/null
docker compose run --rm -T $slot_env -e RAILS_ENV=test -e DISABLE_SPRING=1 --env-from-file rust/config/test-mode.env \
  web bundle exec rails runner rust/scripts/lti/setup.rb 2>/tmp/lti-crypto-setup-$SLOT.err | tail -1 > "$setup_json"

docker compose run --rm -T $slot_env -e RAILS_ENV=test -e DISABLE_SPRING=1 --env-from-file rust/config/test-mode.env \
  -v "$setup_json:$setup_json:ro" \
  -v "$vectors:$vectors:ro" \
  web bundle exec rails runner rust/scripts/lti/crypto_diff.rb "$rust_url" "$setup_json" "$vectors" "$rails_url"
