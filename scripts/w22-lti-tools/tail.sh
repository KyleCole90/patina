# Gate 1 for the lti-tail2 fixtures: tail.sh NAME (runs NAME_diff.py here
# with lti-tail2/nrps_setup.rb) against slot 4.
set -euo pipefail
S=$(dirname "$(readlink -f "$0")"); cd "$S/../../.."
SLOT=${SLOT:-4}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
seed="$S/../lti-tail2/${2:-nrps}_setup.rb"
if [[ $1 == settings ]]; then seed="$S/../grading-lti/setup_tool_settings.rb"; fi
fixture() {
  if [[ $1 == submissions ]]; then
    # Clear the public schema before seeding, as in diff.py.
    PYTHONPATH="$S/.." python3 -B -c "import gate_db; gate_db.restore('canvas_test_$SLOT', '', $((SLOT+1)))"
    sed -n '1,/^root.update!/p' "$S/seed.rb"
    sed -n '/^course = Course.create!/,$p' "$S/../grading-lti/setup_originality_attempt.rb"
    cat "$S/seed_submissions.rb"
  else
    cat "$seed"
  fi
}
SETUP=$(fixture "$1" | docker exec -i -e DISABLE_SPRING=1 canvas-test-server-$SLOT \
  bundle exec rails runner - 2>&1 | grep '^{' | tail -1)
[[ -n $SETUP ]] || { echo "setup failed" >&2; exit 1; }
if [[ $1 == submissions ]]; then
  curl -sS -H "X-Canvas-Test-Reset: 1" "http://$(ip canvas-test-server-$SLOT):3000/" >/dev/null
fi
if [[ -n ${RAILS_ONLY:-} ]]; then RUST=http://$(ip canvas-test-server-$SLOT):3000; else RUST=http://$(ip canvas-rust-test-server-$SLOT):3000; fi
CANVAS_DB=canvas_test_$SLOT REDIS_DB=$((SLOT + 1)) python3 -B -u $S/$1_diff.py "http://$(ip canvas-test-server-$SLOT):3000" "$RUST" "$SETUP"
