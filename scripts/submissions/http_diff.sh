#!/usr/bin/env bash
# Gate 1 HTTP parity for route group `submissions` on slot SLOT (default 12).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-12}
export SLOT
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 -u rust/scripts/submissions/http_diff.py \
  "http://$(ip canvas-test-server-$SLOT):3000" \
  "http://$(ip canvas-rust-test-server-$SLOT):3000"
