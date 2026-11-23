#!/usr/bin/env bash
# Regenerate crates/web/src/routes/dev_keys/scopes.json from Rails.
set -euo pipefail
cd "$(dirname "$0")/../../.."
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 canvas-lms-web-1 bash -c \
  "cd /usr/src/app && bin/rails runner rust/scripts/dev-keys/gen-scopes.rb rust/crates/web/src/routes/dev_keys/scopes.json" 2>&1 | grep -v DEPRECATION
