#!/usr/bin/env bash
# Run spec files across N workers and record every example's status.
# Worker n gets its own database (canvas_test_n, cloned from canvas_test),
# redis db and file store (PARALLEL_INDEX=n+1; redis dbs 0 and 1 stay free
# for other users of canvas_test), Chrome container, and in
# external mode its own Rails test server. In rust mode the specs talk to a
# Rust server, canvas-rust-test-server-n, in front of that Rails server; its
# log goes to rust/runs/<run>/rust-n.log. Workers pull files from one queue
# and write RSpec JSON per file to rust/runs/<run>/results/, and each
# example's start and finish time to examples/. Rerunning a run skips files
# that already have results and retries the rest.
#
# Usage: rust/scripts/parallel-specs.sh <run> <stock|external|rust> [files/dirs]
#   N=8          workers (at most 14, one redis db each)
#   SLOTS="1 2 3" slot numbers to use instead of 1..N (N is their count)
#   FILE_TIMEOUT=5400  seconds before a spec file is killed
#   SUITE=rust/oracle/check-suite.txt  run only the example ids listed there
#   RUST_JOBS_ONLY=1   run jobs only via the Rust worker (skip Rails Delayed::Testing.drain)
#   CANVAS_BUILD_PROFILE=gate  cargo profile for the rust-mode binary (or release)
set -uo pipefail
cd "$(dirname "$0")/../.." || exit
run=${1:?usage: parallel-specs.sh <run> <stock|external|rust> [files]}
mode=${2:?usage: parallel-specs.sh <run> <stock|external|rust> [files]}
shift 2
[[ $mode == stock || $mode == external || $mode == rust ]] || { echo "mode must be stock, external or rust" >&2; exit 2; }
N=${N:-8}
FILE_TIMEOUT=${FILE_TIMEOUT:-5400}
INFRA_ERRORS='too many clients already|the database system is (starting up|shutting down)|ConnectionNotEstablished'
(( N >= 1 && N <= 14 )) || { echo "N must be 1..14" >&2; exit 2; }
read -ra slots <<<"${SLOTS:-$(seq 1 "$N")}"
N=${#slots[@]}
dir=rust/runs/$run
mkdir -p "$dir"/{results,logs,traffic,examples}
exec 9>"$dir/lock"
flock -n 9 || { echo "$run is already running" >&2; exit 1; }
if [[ -e $dir/mode && $(cat "$dir/mode") != "$mode" ]]; then
  echo "$run was started in $(cat "$dir/mode") mode" >&2
  exit 2
fi
echo "$mode" >"$dir/mode"
rm -rf "$dir/claims" && mkdir "$dir/claims"
# the id list is fixed on the first invocation, like the queue
if [[ -n ${SUITE:-} && ! -e $dir/suite.txt ]]; then cp "$SUITE" "$dir/suite.txt" || exit 1; fi
# `file[id,id,...]` for files in suite.txt, else the file itself
spec_arg() {
  [[ -e $dir/suite.txt ]] || { echo "$1"; return; }
  awk -v f="$1[" 'index($0, f) == 1 { sub(/^[^[]*\[/, ""); sub(/\]$/, ""); ids = ids (ids ? "," : "") $0 }
    END { print f ids "]" }' "$dir/suite.txt"
}

# The queue is fixed on the first invocation. Files with a known wall time
# from earlier runs go longest first; unknown ones go first, selenium ahead.
if [[ ! -s $dir/queue ]]; then
  targets=("$@")
  ((${#targets[@]})) || targets=(spec/selenium spec/apis)
  find "${targets[@]}" -name '*_spec.rb' | sort -u |
    { if [[ -e $dir/suite.txt ]]; then grep -Fxf <(cut -d'[' -f1 "$dir/suite.txt" | sort -u); else cat; fi; } |
    awk -v times=<(cat rust/runs/*/times.tsv 2>/dev/null) '
      BEGIN { while ((getline line < times) > 0) { split(line, c, "\t"); if (c[3] > t[c[1]]) t[c[1]] = c[3] } }
      { print ($0 in t ? t[$0] : ($0 ~ /^spec\/selenium/ ? 1e9 : 1e8)) "\t" $0 }' |
    sort -t$'\t' -k1,1nr -k2 | cut -f2 >"$dir/queue"
fi
[[ -s $dir/queue ]] || { echo "no spec files queued" >&2; rm -f "$dir/queue"; exit 1; }

network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
psql() { docker exec -i canvas-lms-postgres-1 psql -U postgres -v ON_ERROR_STOP=1 -q "$@"; }
mounts="-v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"

start_server() {
  local n=$1
  shift
  env "CANVAS_TEST_SERVER_NAME=canvas-test-server-$n" "CANVAS_TEST_SERVER_LOG=$dir/server-$n.log" \
    "CANVAS_TEST_SERVER_ARGS=-e PARALLEL_INDEX=$((n + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$n -e USE_OPTIMIZED_JS=true $mounts" \
    rust/scripts/rails-test-server.sh "$@" >/dev/null
}
# the Rust server in front of worker n's Rails server, on worker n's DB and
# redis db; `docker logs -f` copies its log until the container goes away
start_rust() {
  local n=$1
  shift
  local rust_args="-e PARALLEL_INDEX=$((n + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$n -e USE_OPTIMIZED_JS=true"
  [[ ${RUST_JOBS_ONLY:-0} == 1 ]] && rust_args="$rust_args -e CANVAS_RUST_JOBS_ONLY=1"
  env "CANVAS_RUST_SERVER_NAME=canvas-rust-test-server-$n" "CANVAS_RUST_BIN=$dir/canvas-server" \
    "CANVAS_RUST_UPSTREAM=http://canvas-test-server-$n:3000" \
    "CANVAS_RUST_SERVER_ARGS=$rust_args" \
    rust/scripts/rust-test-server.sh "$@" >/dev/null || return 1
  [[ ${1:-} == --stop ]] || { docker logs -f "canvas-rust-test-server-$n" >>"$dir/rust-$n.log" 2>&1 & }
}
start_servers() {
  start_server "$1" || return 1
  if [[ $mode == rust ]]; then start_rust "$1" || return 1; fi
}
server_healthy() {
  docker exec "canvas-test-server-$1" curl -fs -m 10 -o /dev/null http://localhost:3000/health_check 2>/dev/null &&
    { [[ $mode != rust ]] ||
      docker exec "canvas-rust-test-server-$1" curl -fs -m 10 -o /dev/null http://localhost:3000/health_check 2>/dev/null; }
}

stop_worker() {
  local n=$1
  start_rust "$n" --stop
  start_server "$n" --stop
  docker rm -f "canvas-spec-$n" "canvas-selenium-$n" "canvas-rce-api-$n" >/dev/null 2>&1 || true
}

# fresh database, Chrome, spec container (and server) for worker n
setup_worker() {
  local n=$1
  stop_worker "$n"
  psql -c "DROP DATABASE IF EXISTS canvas_test_$n WITH (FORCE)" -c "CREATE DATABASE canvas_test_$n TEMPLATE canvas_test_tmpl" || return 1
  docker run -d --rm --init --name "canvas-selenium-$n" --network "$network" --shm-size 2g \
    selenium/standalone-chromium:145.0 >/dev/null || return 1
  rust/scripts/rce-api.sh "canvas-rce-api-$n" || return 1
  local envs=(-e RAILS_ENV=test -e "PARALLEL_INDEX=$((n + 1))" -e "CANVAS_DATABASE_TEST=canvas_test_$n"
    -e "SELENIUM_URL=http://canvas-selenium-$n:4444/wd/hub" -e "RCE_HOST=http://canvas-rce-api-$n" -e SUPPRESS_OUTPUT=1 -e DISABLE_SPRING=1
    -e SPEC_TIME_LIMIT_ABSOLUTE=180 -e USE_OPTIMIZED_JS=true)
  [[ $mode == external ]] && envs+=(-e "CANVAS_EXTERNAL_SERVER=http://canvas-test-server-$n:3000"
    --env-from-file rust/config/test-mode.env)
  [[ $mode == rust ]] && envs+=(-e "CANVAS_EXTERNAL_SERVER=http://canvas-rust-test-server-$n:3000"
    --env-from-file rust/config/test-mode.env)
  [[ ${RUST_JOBS_ONLY:-0} == 1 ]] && envs+=(-e CANVAS_RUST_JOBS_ONLY=1 -e "CANVAS_JOBS_AUDIT_LOG=$dir/jobs-audit-$n.tsv")
  # shellcheck disable=SC2086
  docker compose run -d --rm --name "canvas-spec-$n" "${envs[@]}" $mounts \
    -v "$PWD/rust/config/selenium.yml:/usr/src/app/config/selenium.yml:ro" \
    web sleep infinity >/dev/null 2>&1 || return 1
  for _ in $(seq 1 60); do
    docker exec "canvas-spec-$n" curl -fs -m 2 -o /dev/null "http://canvas-selenium-$n:4444/status" && break
    sleep 1
  done
  if [[ $mode != stock ]]; then start_servers "$n" || return 1; fi
}

# Puma's request log line: ip - - [time] "GET /path HTTP/1.1" 200 - 0.0123
slice_traffic() {
  local n=$1 f=$2 from=$3 out=$4
  local log=$dir/server-$n.log
  [[ -f $log ]] || return 0
  tail -c +"$((from + 1))" "$log" |
    awk -v f="$f" -v n="$n" -F'"' 'NF >= 3 && $2 ~ /^[A-Z]+ / {
        split($2, r, " "); split($3, s, " ")
        if (r[2] != "/health_check") print f "\t" n "\t" r[1] "\t" r[2] "\t" s[1] "\t" s[3] }' >"$out"
}

worker() {
  local n=$1 f slug json from t0 rc
  while IFS= read -r f; do
    slug=${f//\//__}
    slug=${slug%.rb}
    json=$dir/results/$slug.json
    [[ -s $json ]] && continue
    mkdir "$dir/claims/$slug" 2>/dev/null || continue
    if [[ $mode != stock ]] && ! server_healthy "$n"; then
      echo "worker $n: restarting dead server before $f" >&2
      start_rust "$n" --stop
      start_server "$n" --stop
      start_servers "$n" || { echo "worker $n: server won't start" >&2; return 1; }
    fi
    from=$(stat -c %s "$dir/server-$n.log" 2>/dev/null || echo 0)
    t0=$SECONDS
    timeout -k 30 "$FILE_TIMEOUT" docker exec "canvas-spec-$n" bin/rspec "$(spec_arg "$f")" \
      --format progress --format json --out "$json.tmp" \
      --require ./rust/scripts/example_times.rb --format ExampleTimes --out "$dir/examples/$slug.tsv" \
      >"$dir/logs/$slug.log" 2>&1
    rc=$?
    if ((rc == 124 || rc == 137)); then
      docker exec "canvas-spec-$n" pkill -f rspec >/dev/null 2>&1
      echo "worker $n: $f timed out after ${FILE_TIMEOUT}s" >>"$dir/logs/$slug.log"
    fi
    # a file that lost its database connection is an infra failure; leave it for the rerun
    if jq -e '.examples' "$json.tmp" >/dev/null 2>&1 && ! grep -qE "$INFRA_ERRORS" "$dir/logs/$slug.log"; then
      mv "$json.tmp" "$json"
    else
      rm -f "$json.tmp"
    fi
    printf '%s\t%s\t%s\t%s\n' "$f" "$n" "$((SECONDS - t0))" "$rc" >>"$dir/times.tsv"
    [[ $mode != stock ]] && slice_traffic "$n" "$f" "$from" "$dir/traffic/$slug.tsv"
  done <"$dir/queue"
}

teardown() {
  for n in "${slots[@]}"; do stop_worker "$n" & done
  wait
}
trap 'teardown; exit 130' INT TERM

# one Rust binary per run, so a rebuild elsewhere can't change it mid-run
if [[ $mode == rust && ! -x $dir/canvas-server ]]; then
  profile=${CANVAS_BUILD_PROFILE:-gate}
  (cd rust && CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
    scripts/cargo-slot.sh nice mise exec rust@stable -- cargo build --quiet --profile "$profile" --target x86_64-unknown-linux-musl -p canvas-server &&
    cp "${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/$profile/canvas-server" "../$dir/canvas-server") ||
    { echo "could not build the Rust server" >&2; exit 1; }
  git rev-parse HEAD >"$dir/canvas-server.rev"
fi

# one template per invocation, migrated directly with canvas-migrate (no Rails
# db:test:prepare needed), so every worker starts from the same fresh schema
pg_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
pg_pw=$(docker exec canvas-lms-postgres-1 printenv POSTGRES_PASSWORD)
migrate_bin=${CANVAS_MIGRATE_BIN:-}
if [[ -z $migrate_bin ]]; then
  profile=${CANVAS_BUILD_PROFILE:-gate}
  migrate_bin="${CARGO_TARGET_DIR:-rust/target}/x86_64-unknown-linux-musl/$profile/canvas-migrate"
  if [[ ! -x $migrate_bin ]]; then
    (cd rust && CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
      scripts/cargo-slot.sh nice mise exec rust@stable -- \
      cargo build --quiet --profile "$profile" --target x86_64-unknown-linux-musl -p canvas-migrate) ||
      { echo "could not build canvas-migrate" >&2; exit 1; }
  fi
fi
psql -c "DROP DATABASE IF EXISTS canvas_test_tmpl WITH (FORCE)" &&
  DATABASE_URL="postgres://postgres:$pg_pw@$pg_ip:5432/canvas_test_tmpl" "$migrate_bin" test prepare >/dev/null ||
  { echo "could not prepare canvas_test_tmpl with canvas-migrate" >&2; exit 1; }

pids=()
for n in "${slots[@]}"; do setup_worker "$n" & pids+=($!); done
for p in "${pids[@]}"; do wait "$p" || { echo "worker setup failed" >&2; teardown; exit 1; }; done

# selenium needs the production build (as in Canvas CI): the dev build's React
# warnings fail examples through the browser console check
docker exec "canvas-spec-${slots[0]}" test -s public/dist/webpack-production/webpack-manifest.json ||
  { echo "build assets first: docker compose run --rm web yarn webpack-production" >&2; teardown; exit 1; }

start=$(date +%s)
for n in "${slots[@]}"; do worker "$n" & done
wait
end=$(date +%s)
if [[ ${RUST_JOBS_ONLY:-0} == 1 ]]; then
  for n in "${slots[@]}"; do
    psql -d "canvas_test_$n" -At -F $'\t' -c \
      "SELECT 'DELAYED', queue, tag, count(*) FROM delayed_jobs GROUP BY 1,2,3
       UNION ALL
       SELECT 'FAILED', queue, tag, count(*) FROM failed_jobs GROUP BY 1,2,3" \
      >"$dir/jobs-end-db-$n.tsv" 2>/dev/null || true
  done
fi
teardown
printf '%s\t%s\t%s\t%s\n' "$start" "$end" "$N" "$(wc -l <"$dir/queue")" >>"$dir/wall.tsv"

done_files=$(find "$dir/results" -name '*.json' | wc -l)
echo "$run ($mode, N=$N): $((end - start))s, $done_files/$(wc -l <"$dir/queue") files with results"
jq -r '.examples[].status' "$dir"/results/*.json 2>/dev/null | sort | uniq -c
