#!/usr/bin/env bash
# Run the whole benchmark protocol against one target and write
# rust/bench/results/<target>/<timestamp>/ (see README.md).
#
#   run.sh <target-name> <base-url>
#
# The target's server must already exist as container $BENCH_SERVER on the
# bench network (rails.sh creates it for Rails); run.sh stops it, restores
# canvas_bench from the dump, starts it again, and measures from there.
#
# Environment:
#   BENCH_SMOKE=1     smoke test: one level (8 users), 5s warmup, one 20s run;
#                     the quiet check is recorded but not enforced, and every
#                     output is labelled NOT A MEASUREMENT
#   LEVELS            concurrency levels (default "1 8 32 128")
#   WARMUP, DURATION, RUNS  override 60s, 5m, 3 (the SLO capacity sweep)
#   PROBE_REFERENCE   probe.tsv of an earlier run to check this one against
#   BREAK_ENDPOINT    an endpoint (one with a {course} id) given a course id
#                     that does not exist for the whole run: the INVALID control
set -uo pipefail
source "$(dirname "$0")/lib.sh"

[[ $# -eq 2 ]] || { echo "usage: run.sh <target-name> <base-url>" >&2; exit 2; }
target=$1
base_url=${2%/}
smoke=${BENCH_SMOKE:-}
if [[ -n "$smoke" ]]; then
  levels=${LEVELS:-8} warmup=5s duration=20s runs=1
else
  levels=${LEVELS:-1 8 32 128} warmup=${WARMUP:-60s} duration=${DURATION:-5m} runs=${RUNS:-3}
fi
out=$BENCH_DIR/results/$target/$(date -u +%Y%m%dT%H%M%SZ)${smoke:+-smoke}
mkdir -p "$out"
log() { echo "[run $(date -u +%H:%M:%S)] $*" | tee -a "$out/run.log"; }
[[ -n "$smoke" ]] && echo "SMOKE TEST: NOT A MEASUREMENT. Numbers here only show the harness works." >"$out/SMOKE-NOT-A-MEASUREMENT"
log "target=$target base_url=$base_url levels=[$levels] warmup=$warmup runs=${runs}x$duration ${smoke:+SMOKE}"

# 1. Quiet host.
if ! "$BENCH_DIR/quiet-check.sh" >"$out/quiet-check.txt" 2>&1; then
  if [[ -z "$smoke" ]]; then
    log "host is not quiet; refusing to measure (see quiet-check.txt)"
    cat "$out/quiet-check.txt"
    exit 1
  fi
  log "host is not quiet (smoke test, continuing)"
fi

# 2. Machine state.
{
  echo "## date"; date -u
  echo "## git"; git -C "$REPO_DIR" rev-parse HEAD; git -C "$REPO_DIR" status --short | head -20
  echo "## uptime / load average"; uptime; cat /proc/loadavg
  echo "## cpu"; nproc; lscpu | grep -E 'Model name|^CPU\(s\)|Thread|MHz'
  echo "## governor"; cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor | sort | uniq -c
  echo "## memory"; free -g
  echo "## kernel"; uname -a
  echo "## docker containers"; docker ps --format '{{.Names}}\t{{.Image}}\t{{.Status}}'
  echo "## runner jobs"; pgrep -ax Runner.Worker || echo none
  echo "## images"; echo "pg=$BENCH_PG_IMAGE redis=$BENCH_REDIS_IMAGE k6=$BENCH_K6_IMAGE"
  echo "## dump"; cat "$(dirname "$BENCH_DUMP")/SHA256SUMS" 2>/dev/null
} >"$out/machine.txt" 2>&1

# 3. Fresh data: restore the dump, production-like settings, cold caches.
sums=$(dirname "$BENCH_DUMP")/SHA256SUMS
if ! (cd "$(dirname "$BENCH_DUMP")" && sha256sum --quiet -c "$sums"); then
  log "dump or fixtures do not match $sums; refusing"
  exit 1
fi
"$BENCH_DIR/infra.sh"
docker inspect "$BENCH_SERVER" >/dev/null 2>&1 || { log "no $BENCH_SERVER container; start the target first"; exit 1; }
log "restoring $BENCH_DB from $BENCH_DUMP"
docker stop -t 30 "$BENCH_SERVER" >/dev/null
bench_psql -c "DROP DATABASE IF EXISTS $BENCH_DB WITH (FORCE)" -c "CREATE DATABASE $BENCH_DB"
docker exec "$BENCH_PG" pg_restore -U postgres -j 8 -d "$BENCH_DB" "/bench-state/${BENCH_DUMP#"$BENCH_STATE"/}" ||
  { log "pg_restore failed"; exit 1; }
bench_psql -c "ALTER DATABASE $BENCH_DB SET synchronous_commit = on"
# The dump's precreated weekly and monthly partitions run out as it ages
# (writes then fail on a missing messages_<year>_<week>). Production's
# periodic jobs create them daily and the bench runs no worker, so run
# Canvas's own partitioners here, the same for every target.
"$BENCH_DIR/rails.sh" exec bundle exec rails runner \
  'Messages::Partitioner.process; Auditors::ActiveRecord::Partitioner.process; Quizzes::QuizSubmissionEventPartitioner.process' \
  >>"$out/run.log" 2>&1 || { log "partition maintenance failed"; exit 1; }
bench_psql -d "$BENCH_DB" -c "ANALYZE"
docker restart "$BENCH_PG" "$BENCH_REDIS" >/dev/null
"$BENCH_DIR/infra.sh"
bench_psql -d "$BENCH_DB" -F $'\t' -c "SELECT name, setting, unit, source FROM pg_settings WHERE source NOT IN ('default', 'override') ORDER BY name" >"$out/postgres-settings.tsv"
bench_psql -d "$BENCH_DB" -c "SHOW synchronous_commit" >>"$out/postgres-settings.tsv"

# 4. Placement: identical for every target.
placement_ok=1
for c in "$BENCH_SERVER" "$BENCH_PG" "$BENCH_REDIS"; do
  cpus=$(docker inspect -f '{{.HostConfig.CpusetCpus}}' "$c")
  echo -e "$c\t$cpus" >>"$out/placement.tsv"
  [[ "$cpus" == "$BENCH_SERVER_CPUS" ]] || placement_ok=0
done
echo -e "bench-k6\t$BENCH_K6_CPUS" >>"$out/placement.tsv"
if (( ! placement_ok )); then log "server, Postgres or Redis not pinned to $BENCH_SERVER_CPUS; refusing"; cat "$out/placement.tsv"; exit 1; fi
docker inspect -f '{{.Config.Image}} {{json .Config.Cmd}} {{json .Config.Env}}' "$BENCH_SERVER" >"$out/server-container.txt"

k6() {
  local name=$1
  shift
  docker run --rm --name "$name" --network "$BENCH_NET" --cpuset-cpus "$BENCH_K6_CPUS" --user "$(id -u):$(id -g)" \
    -v "$BENCH_DIR:/bench:ro" -v "$BENCH_FIXTURES:/state/fixtures.json:ro" -v "$out:/out" \
    -e BASE_URL="$base_url" -e BREAK_ENDPOINT="${BREAK_ENDPOINT:-}" "$@"
}

# 5. Start the server and time it to its first good request.
log "starting $BENCH_SERVER"
k6 bench-k6-startup "$BENCH_K6_IMAGE" run -q /bench/k6/startup.js >>"$out/run.log" 2>&1 &
poller=$!
sleep 3
docker start "$BENCH_SERVER" >/dev/null
wait "$poller"
started=$(docker inspect -f '{{.State.StartedAt}}' "$BENCH_SERVER")
ruby -rjson -rtime -e '
  poll = JSON.parse(File.read(ARGV[0]))
  start_ms = (Time.iso8601(ARGV[1]).to_r * 1000).to_i
  s = poll["first_success_ms"] && (poll["first_success_ms"] - start_ms) / 1000.0
  File.write(ARGV[2], JSON.pretty_generate(poll.merge("container_started_at" => ARGV[1], "startup_seconds" => s)))
  abort "server never answered" unless s
' "$out/startup-poll.json" "$started" "$out/startup.json" || { log "server did not start"; exit 1; }
log "startup: $(ruby -rjson -e 'puts JSON.parse(File.read(ARGV[0]))["startup_seconds"]' "$out/startup.json")s to first good request"

# 6. Sessions, then the correctness probe.
k6 bench-k6-login "$BENCH_K6_IMAGE" run -q /bench/k6/login.js 2>&1 | tee -a "$out/run.log"
k6 bench-k6-probe "$BENCH_K6_IMAGE" run -q /bench/k6/probe.js 2>&1 | tee -a "$out/run.log"
ruby "$BENCH_DIR/compare-probe.rb" "$out/probe.tsv" "${PROBE_REFERENCE:-}" >"$out/probe-check.txt"
log "probe: $(tail -1 "$out/probe-check.txt")"

# 7. The measured runs.
cpu_usec() { awk '$1=="usage_usec"{print $2}' "/sys/fs/cgroup/system.slice/docker-$(docker inspect -f '{{.Id}}' "$1").scope/cpu.stat"; }
seed=0
for vus in $levels; do
  for i in warmup $(seq 1 "$runs"); do
    label=vus${vus}-$i
    dur=$([[ $i == warmup ]] && echo "$warmup" || echo "$duration")
    seed=$((seed + 1))
    "$BENCH_DIR/sample.sh" "$out/$label" "$BENCH_SERVER" "$BENCH_PG" "$BENCH_REDIS" bench-k6 &
    sampler=$!
    before=$(for c in "$BENCH_SERVER" "$BENCH_PG" "$BENCH_REDIS"; do echo -n "$(cpu_usec "$c") "; done)
    t0=$(date +%s.%N)
    k6 bench-k6 -e VUS="$vus" -e DURATION="$dur" -e RUN_SEED="$seed" -e LABEL="$label" \
      "$BENCH_K6_IMAGE" run -q /bench/k6/load.js >"$out/$label.k6.log" 2>&1
    t1=$(date +%s.%N)
    after=$(for c in "$BENCH_SERVER" "$BENCH_PG" "$BENCH_REDIS"; do echo -n "$(cpu_usec "$c") "; done)
    kill "$sampler"; wait "$sampler" 2>/dev/null
    echo -e "$label\t$t0\t$t1\t$before\t$after" >>"$out/cpu-window.tsv"
    log "$label done ($dur at $vus users)"
  done
done

# 8. Summary.
ruby "$BENCH_DIR/report.rb" "$out" >"$out/summary.md"
log "summary: $out/summary.md"
grep -E '^\*\*Verdict' "$out/summary.md" | tee -a "$out/run.log"
