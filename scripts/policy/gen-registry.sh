#!/usr/bin/env bash
# Regenerate rust/crates/policy/src/registry/table.rs from the Ruby registry.
set -euo pipefail
cd "$(dirname "$0")/../../.."
out=rust/crates/policy/src/registry/table.rs
docker compose run --rm -T -e RAILS_ENV=test -e DISABLE_SPRING=1 web \
  bin/rails runner rust/scripts/policy/gen-registry.rb >"$out.tmp" 2>/dev/null
mv "$out.tmp" "$out"
mise exec rust@stable -- rustfmt --edition 2024 "$out"
echo "wrote $out ($(grep -c 'name:' "$out") permissions)"
