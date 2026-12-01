#!/usr/bin/env bash
# usage: run.sh <target>  (rust/scripts/assignments/w16tail/<target>/{setup.rb,steps.py[,verify.rb]}) on slot SLOT (default 6)
# Fixtures are copied into the web container's /tmp, so this runs from any checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
t=$1; slot=${SLOT:-6}; d=$here/$t
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=/scratch/wave16-leftovers/assignments-tail/parity; mkdir -p "$out"
cdir=/tmp/w16tail-$slot
docker exec "$web" rm -rf "$cdir"; docker exec "$web" mkdir -p "$cdir"; docker cp "$d" "$web:$cdir/$t" >/dev/null
runner() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$slot "$@"; }
runner "$web" bash -c "cd /usr/src/app && bin/rails runner $cdir/$t/setup.rb" 2>&1 | tee "$out/$t.setup.log" \
  | grep '^FIXTURES=' | sed 's/^FIXTURES=//' >"$out/$t.json"
[[ -s $out/$t.json ]] || { tail -20 "$out/$t.setup.log"; exit 2; }
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
status=0
STEPS_DIR=$d python3 /home/kyle/dev/canvas-lms/rust/scripts/assignments/w16/twin_diff.py "http://$(ip canvas-test-server-$slot):3000" \
  "http://$(ip canvas-rust-test-server-$slot):3000" "$out/$t.json" "$d/steps.py" || status=1
if [[ -f $d/verify.rb ]]; then
  runner -e FIXTURES="$(cat "$out/$t.json")" "$web" bash -c "cd /usr/src/app && bin/rails runner $cdir/$t/verify.rb" 2>&1 | tee "$out/$t.verify.log" | grep -q "^STATE_OK" || status=1
  sed -n '/^DB /,$p' "$out/$t.verify.log" | grep -v "^DB OK" | head -80
fi
echo "STATUS=$status"
exit $status
