#!/usr/bin/env bash
# Gate 1 for w24-saml: run.sh [CASESET]
# Starts slot SLOT's Rails and Rust servers with config/saml.yml (and its
# key pair) mounted in both, seeds the SAML roots, and diffs every case.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-1}
keys=${SAML_KEYS:-/scratch/wave24/saml/keys}
cfg=$(mktemp); chmod 644 "$cfg"
cat > "$cfg" <<YML
test:
  entity_id: "http://canvas.example.com/saml2"
  tech_contact_name: "Gate Admin"
  tech_contact_email: "gate@example.com"
  encryption:
    private_key: saml/samlkey.pem
    certificate: saml/samlcert.pem
YML
mounts="-v $cfg:/usr/src/app/config/saml.yml:ro -v $keys:/usr/src/app/config/saml:ro"
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log $mounts"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro $mounts"
export CANVAS_RUST_BIN=${CANVAS_RUST_BIN:-/scratch/cargo/w24-saml/x86_64-unknown-linux-musl/gate/canvas-server}
seed_file=$(mktemp)
trap 'rm -f "$seed_file" "$cfg" "$seed_file.fx" "$seed_file.extra"' EXIT
rust/scripts/rails-test-server.sh --stop >/dev/null 2>&1 || true
rust/scripts/rails-test-server.sh >/dev/null
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust/scripts/rust-test-server.sh --stop >/dev/null 2>&1 || true
  rust/scripts/rust-test-server.sh >/dev/null
fi
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
export SAML_FIXTURES="$d/fixtures.json"
if [[ "${1:-}" == w26_debug ]]; then
  # The response and assertion must both carry the same IdP signature.
  export SAML_FIXTURES="$seed_file.fx"
  docker exec -i "$CANVAS_TEST_SERVER_NAME" bundle exec ruby - /usr/src/app/config/saml/samlcert.pem <"$d/gen.rb" >"$SAML_FIXTURES"
fi
fp=$(python3 -c "import json;print(json.load(open('$SAML_FIXTURES'))['idp_fp'])")
cert=$(python3 -c "import json;print(json.load(open('$SAML_FIXTURES'))['idp_cert'])")
sed -e "s|__IDP_FP__|$fp|" -e "s|__IDP_CERT__|$cert|" "$d/w24saml.rb" > "$seed_file.extra"
if [[ "${1:-}" == w26_debug ]]; then
  echo 'Account.site_admin.enable_feature!(:record_saml_certificates)' >> "$seed_file.extra"
  echo 'ids[:debug_gid] = saac.global_id' >> "$seed_file.extra"
fi
sed "/^# EXTRA_SEED/r $seed_file.extra" "$d/seed.rb" > "$seed_file"
rm -f "$seed_file.extra"
seed="docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - < '$seed_file'"
rails_url="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
rust_url="$rails_url"
if [[ "${RAILS_ONLY:-0}" != "1" ]]; then
  rust_url="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"
fi
python3 -B "$d/diff.py" "${1:-w24_saml}" "$rails_url" "$rust_url" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
