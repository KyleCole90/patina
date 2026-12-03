#!/usr/bin/env bash
# graphql-a gate 1: SLOT=1 CANVAS_RUST_BIN=<rel path> rust/scripts/graphql/w16/raised.sh
# Starts the slot's servers, then GetProgressOverview normally and with
# submissions renamed away (a failed statement on both servers),
# and compares the ErrorReport rows each server wrote.
set -euo pipefail
cd "$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir)/.."
SLOT=${SLOT:-1}
W=${W16_DIR:-$PWD/rust/scripts/graphql/w16}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME=canvas-test-server-$SLOT
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$SLOT
export CANVAS_RUST_UPSTREAM=http://canvas-test-server-$SLOT:3000
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
rust/scripts/rails-test-server.sh | tail -1
rust/scripts/rust-test-server.sh | tail -1
docker compose run --rm --no-deps -T -v "$W:/usr/src/app/rust/scripts/graphql/w16:ro" -e RAILS_ENV=test -e CANVAS_DATABASE_TEST=canvas_test_${SLOT} -e PARALLEL_INDEX=$((SLOT + 1)) \
  -e DISABLE_SPRING=1 web bundle exec rails runner rust/scripts/graphql/w16/raised_setup.rb 2>/dev/null | grep '^{' > /tmp/w16_raised_${SLOT}.json
sql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -d canvas_test_${SLOT} -At -c "$1"; }
ip() { docker inspect "$1" -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}'; }
diff_run() {
  python3 "$W/raised_diff.py" "http://$(ip canvas-test-server-${SLOT}):3000" "http://$(ip canvas-rust-test-server-${SLOT}):3000" \
    /tmp/w16_raised_${SLOT}.json rust/crates/web/src/routes/graphql/ops_reads/get_progress_overview.graphql "$1"
}
diff_run 0 || true
before=$(sql "select coalesce(max(id),0) from error_reports")
sql "alter table submissions rename to subs_gone_graphql_a"
trap 'sql "alter table if exists subs_gone_graphql_a rename to submissions"' EXIT
diff_run 1 || true
sql "alter table subs_gone_graphql_a rename to submissions"
echo "ErrorReports written while forced (rails then rust, alternating):"
sql "select id, category, url, left(message, 90) from error_reports where id > $before order by id"
