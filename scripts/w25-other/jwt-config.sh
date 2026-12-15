#!/usr/bin/env bash
# Run with a private, disposable security.yml mounted only in this slot.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
source "$d/env.sh"
dir=$(mktemp -d)
config=$dir/security.yml
cleanup() {
  rust/scripts/rust-test-server.sh --stop
  rust/scripts/rails-test-server.sh --stop
  rm -f "$config"
  rmdir "$dir"
}
trap cleanup EXIT
rust/scripts/rust-test-server.sh --stop
rust/scripts/rails-test-server.sh --stop
keys='[]'
if [[ ${1:-} == bad ]]; then keys='["too-short"]'; fi
# Keep the slot's database encryption key unchanged. Override just
# the JWT key list in the test environment, after its YAML merge.
cat config/security.yml >"$config"
printf '\n  jwt_encryption_keys: %s\n' "$keys" >>"$config"
chmod 644 "$config"
VARIANT=jwt_config W25_SECURITY_CONFIG=$config "$d/run.sh" jwt_config
