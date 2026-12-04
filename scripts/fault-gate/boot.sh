#!/usr/bin/env bash
# Fault gate, boot half: without `encryption_key` neither server starts.
# Rails' `CanvasSecurity.validate_encryption_key` raises in to_prepare, and
# canvas-server refuses an ENCRYPTION_KEY under 20 characters. Prints each
# side's exit status and last error line. Usage: boot.sh (CANVAS_RUST_BIN set)
set -uo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-5}
tmp=${FAULT_TMP:-/tmp/fault-gate-$SLOT}
mkdir -p "$tmp"
python3 -I "$script_dir/strip_security.py" encryption_key <config/security.yml >"$tmp/security-noenc.yml"
slot_env=(-e "PARALLEL_INDEX=$((SLOT + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_$SLOT")
out=$(docker compose run --rm -T "${slot_env[@]}" -e RAILS_ENV=test -e DISABLE_SPRING=1 \
  -v "$tmp/security-noenc.yml:/usr/src/app/config/security.yml:ro" web \
  bundle exec rails runner 'puts :booted' 2>&1)
echo "rails exit=$? $(grep -m1 -oE 'encryption key[^"]*|booted' <<<"$out")"
out=$(docker compose run --rm -T --no-deps "${slot_env[@]}" -e CANVAS_TEST_SERVER_MODE=1 -e ENCRYPTION_KEY= -e CANVAS_UPSTREAM=http://canvas-test-server-$SLOT:3000 \
  -e "CANVAS_SESSION_SECRET=$(grep ^CANVAS_SESSION_SECRET= rust/config/test-mode.env | cut -d= -f2)" \
  -v "$PWD/${CANVAS_RUST_BIN:?}:/usr/local/bin/canvas-server:ro" --entrypoint /usr/local/bin/canvas-server web 2>&1)
echo "rust exit=$? $(grep -m1 -oE 'ENCRYPTION_KEY[^"]*' <<<"$out")"
