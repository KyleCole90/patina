#!/usr/bin/env bash
# Gate 1 for files: run http_diff.py against slot 8's Rails and Rust test servers.
set -euo pipefail
cd "$(dirname "$0")/../../.."
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 rust/scripts/files/http_diff.py "http://$(ip canvas-test-server-8):3000" "http://$(ip canvas-rust-test-server-8):3000"
