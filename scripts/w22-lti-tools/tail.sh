# Gate 1 for the lti-tail2 fixtures: tail.sh NAME (runs NAME_diff.py here
# with lti-tail2/nrps_setup.rb) against slot 4.
set -euo pipefail
S=$(dirname "$(readlink -f "$0")"); cd "$S/../../.."
SLOT=${SLOT:-4}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
SETUP=$(docker exec -i -e DISABLE_SPRING=1 canvas-test-server-$SLOT \
  bundle exec rails runner - < $S/../lti-tail2/${2:-nrps}_setup.rb 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
if [[ -n ${RAILS_ONLY:-} ]]; then RUST=http://$(ip canvas-test-server-$SLOT):3000; else RUST=http://$(ip canvas-rust-test-server-$SLOT):3000; fi
CANVAS_DB=canvas_test_$SLOT REDIS_DB=$((SLOT + 1)) python3 -B -u $S/$1_diff.py "http://$(ip canvas-test-server-$SLOT):3000" "$RUST" "$SETUP"
