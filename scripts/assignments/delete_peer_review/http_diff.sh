#!/usr/bin/env bash
# delete_peer_review JSON parity on slot SLOT (default 7): responses, then the twins' DB state.
set -euo pipefail
cd "$(dirname "$0")/../../../.."
slot=${SLOT:-7}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/assignments-parity; mkdir -p "$out"
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$@"; }
runner "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/delete_peer_review/setup.rb" 2>&1 \
  | grep '^DPR_FIXTURES=' | sed 's/^DPR_FIXTURES=//' >"$out/delete_peer_review.json"
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
status=0
python3 rust/scripts/assignments/delete_peer_review/http_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/delete_peer_review.json" || status=1
state=$(runner -e DPR_FIXTURES="$(cat "$out/delete_peer_review.json")" "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/assignments/delete_peer_review/verify.rb" 2>&1 | grep '^DPR_STATE=' | sed 's/^DPR_STATE=//')
python3 - "$state" <<'PY' || status=1
import json, sys
s = json.loads(sys.argv[1])
same = s["rails"] == s["rust"]
print("DB state identical" if same else f"DB DIFF\n  rails {s['rails']}\n  rust  {s['rust']}")
sys.exit(0 if same else 1)
PY
exit $status
