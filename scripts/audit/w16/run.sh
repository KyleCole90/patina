#!/usr/bin/env bash
# usage: run.sh <target>  (rust/scripts/audit/w16/<target>/{setup.rb,steps.py[,verify.rb]}) on slot SLOT (default 1)
set -euo pipefail
cd "$(dirname "$0")/../../../.."
t=$1; slot=${SLOT:-1}; d=rust/scripts/audit/w16/$t
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=rust/target/audit-parity; mkdir -p "$out"
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$@"; }
runner "$web" bash -c "cd /usr/src/app && bin/rails runner $d/setup.rb" 2>&1 | tee "$out/w16_$t.setup.log" \
  | grep '^FIXTURES=' | sed 's/^FIXTURES=//' >"$out/w16_$t.json"
[[ -s $out/w16_$t.json ]] || { tail -20 "$out/w16_$t.setup.log"; exit 2; }
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
status=0
python3 rust/scripts/assignments/w14/twin_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/w16_$t.json" "$d/steps.py" || status=1
if [[ -x $d/tokens.sh ]]; then
  $d/tokens.sh "$out/w16_$t.json" "http://$(ip canvas-test-server-$slot):3000" "http://$(ip canvas-rust-test-server-$slot):3000"
fi
if [[ -f $d/verify.rb ]]; then
  runner -e FIXTURES="$(cat "$out/w16_$t.json")" "$web" bash -c "cd /usr/src/app && bin/rails runner $d/verify.rb" 2>&1 | tee /dev/stderr | grep -q "^STATE_OK" || status=1
fi
exit $status
