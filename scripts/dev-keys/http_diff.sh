#!/usr/bin/env bash
# Gate 1 for dev-keys: run http_diff.py against slot 6's Rails and Rust test
# servers (rust/scripts/dev-keys/server.sh starts the Rust one).
set -euo pipefail
cd "$(dirname "$0")/../../.."
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/dev-keys/http_diff.py "http://$(ip canvas-test-server-6):3000" "http://$(ip canvas-rust-test-server-6):3000"
