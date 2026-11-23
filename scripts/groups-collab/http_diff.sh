#!/usr/bin/env bash
# Gate 1 for groups-collab: run http_diff.py against slot 10's Rails and Rust
# test servers (rust/scripts/groups-collab/server.sh starts the Rust one).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-10}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 -u rust/scripts/groups-collab/http_diff.py "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000"
