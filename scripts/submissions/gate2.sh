#!/usr/bin/env bash
# Gate 2: Run check-suite example IDs for the primary `submissions` spec files
# in both `external` (Rails-only) and `rust` modes on SLOT (default 12),
# at most 1 spec process at a time.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-12}
OUT=${OUT:-tmp/submissions-gate2}
MODES=${MODES:-external rust}
mkdir -p "$OUT"

FILES=(
  spec/apis/v1/submissions_api_spec.rb
  spec/apis/v1/peer_reviews_api_spec.rb
  spec/apis/v1/submission_comments_api_spec.rb
  spec/apis/v1/submissions_api_peer_review_spec.rb
  spec/selenium/assignments/assignments_submissions_student_spec.rb
  spec/selenium/assignments/assignments_peer_reviews_spec.rb
  spec/selenium/assignments/assignments_submissions_teacher_spec.rb
  spec/selenium/assignments/assignment_allowed_attempts_spec.rb
  spec/selenium/grades/speedgrader/speedgrader_status_menu_spec.rb
)

if [[ $# -gt 0 ]]; then
  FILES=("$@")
fi

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
chrome="canvas-selenium-$SLOT"
if ! docker ps --format '{{.Names}}' | grep -qx "$chrome"; then
  network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
  docker run -d --rm --init --name "$chrome" --network "$network" --shm-size 2g \
    selenium/standalone-chromium:145.0 >/dev/null
fi

for f in "${FILES[@]}"; do
  mapfile -t ids < <(grep "^${f}\[" rust/oracle/check-suite.txt)
  if [[ ${#ids[@]} -eq 0 ]]; then
    echo "skip $f (0 check-suite ids)"
    continue
  fi
  base=$(basename "$f" .rb)
  for mode in $MODES; do
    if [[ "$mode" == "external" ]]; then
      server="CANVAS_EXTERNAL_SERVER=http://canvas-test-server-$SLOT:3000"
    else
      server="CANVAS_EXTERNAL_SERVER=http://canvas-rust-test-server-$SLOT:3000"
    fi
    log="$OUT/${mode}-${base}.log"
    start=$(date +%s)
    # shellcheck disable=SC2086
    docker compose run --rm -T -e SUPPRESS_OUTPUT=1 -e USE_OPTIMIZED_JS=true \
      $slot_env $mounts \
      -e "SELENIUM_URL=http://$chrome:4444/wd/hub" \
      -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro" \
      -e "$server" --env-from-file rust/config/test-mode.env \
      web bin/rspec "${ids[@]}" >"$log" 2>&1 || true
    counts=$(grep -E '^[0-9]+ examples?, ' "$log" | tail -1 || true)
    echo "$mode $f (${#ids[@]} ids) $(( $(date +%s) - start ))s ${counts:-no summary, see $log}"
  done
done
