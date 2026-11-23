#!/usr/bin/env bash
# Gate 1 for route group `enrollments` on slot 13:
# 1) Read + write-error parity (Rails vs Rust on same DB)
# 2) Mutating write parity (seed -> run writes on Rails + dump DB; re-seed -> run
#    writes on Rust + dump DB; diff status, headers, normalized bodies, and DB rows).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-13}
DB=canvas_test_$SLOT
BIN=${CANVAS_RUST_BIN:-tmp/canvas-server-enrollments}

slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB"
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true $mounts"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
export CANVAS_RUST_BIN="$BIN"

rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null

mkdir -p tmp/enrollments-parity
set -a; source rust/config/test-mode.env; set +a

seed() {
  local out=$1
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB \
    -e ENCRYPTION_KEY="$ENCRYPTION_KEY" -e CANVAS_SESSION_SECRET="$CANVAS_SESSION_SECRET" \
    canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner rust/scripts/enrollments/setup.rb" 2>&1 \
    | tee tmp/enrollments-parity/setup.log | grep '^{' > "$out"
}

dump_db() {
  local out=$1
  docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=$DB \
    canvas-lms-web-1 bash -c "cd /usr/src/app && bin/rails runner '
      puts({
        sections: CourseSection.order(:name).map { |s| [s.name, s.workflow_state, s.sis_source_id, s.integration_id, s.nonxlist_course_id.present?, s.restrict_enrollments_to_section_dates] },
        terms: EnrollmentTerm.order(:name).map { |t| [t.name, t.workflow_state, t.sis_source_id, t.start_at&.iso8601, t.end_at&.iso8601, t.enrollment_dates_overrides.order(:enrollment_type).map { |o| [o.enrollment_type, o.start_at&.iso8601, o.end_at&.iso8601] }] },
        enrollments: Enrollment.order(:type, :workflow_state, :user_id).map { |e| [e.type, e.workflow_state, e.role.name, e.course.name, e.course_section.name, e.user.name] }.sort,
        pairings: TemporaryEnrollmentPairing.order(:ending_enrollment_state, :workflow_state).map { |p| [p.ending_enrollment_state, p.workflow_state] },
      }.to_json)
    '" 2>/dev/null | grep '^{' > "$out"
}

ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
RAILS_URL="http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000"
RUST_URL="http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000"

echo "=== Gate 1a: Reads & write-errors ==="
seed tmp/enrollments-parity/setup.json
python3 rust/scripts/enrollments/http_diff.py reads "$RAILS_URL" "$RUST_URL" tmp/enrollments-parity/setup.json

echo "=== Gate 1b: Mutating writes & DB state ==="
seed tmp/enrollments-parity/setup_rails.json
python3 rust/scripts/enrollments/http_diff.py writes-run "$RAILS_URL" tmp/enrollments-parity/setup_rails.json tmp/enrollments-parity/writes_rails.json
dump_db tmp/enrollments-parity/db_rails.json

seed tmp/enrollments-parity/setup_rust.json
python3 rust/scripts/enrollments/http_diff.py writes-run "$RUST_URL" tmp/enrollments-parity/setup_rust.json tmp/enrollments-parity/writes_rust.json
dump_db tmp/enrollments-parity/db_rust.json

python3 rust/scripts/enrollments/http_diff.py writes-diff \
  tmp/enrollments-parity/writes_rails.json \
  tmp/enrollments-parity/writes_rust.json \
  tmp/enrollments-parity/db_rails.json \
  tmp/enrollments-parity/db_rust.json \
  tmp/enrollments-parity/setup_rails.json \
  tmp/enrollments-parity/setup_rust.json
