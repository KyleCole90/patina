#!/usr/bin/env bash
# Gate 1 for files: run http_diff.py against slot SLOT's (default 8) Rails and Rust test servers.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-8}
export SLOT
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/files/http_diff.py "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000"
