#!/usr/bin/env bash
# probe.sh SET: Rails-only answers for a case set (probe.py)
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
export CASES_DIR="$script_dir"
cd "$(git rev-parse --path-format=absolute --git-common-dir)/.."
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="docker exec -i -e DISABLE_SPRING=1 -e W25CG_SET=$1 canvas-test-server-15 bundle exec rails runner - < $script_dir/seed.rb"
python3 "$script_dir/probe.py" "$1" "http://$(ip canvas-test-server-15):3000" "$seed" canvas_test_15 canvas-test-server-15
