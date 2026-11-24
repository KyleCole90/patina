#!/usr/bin/env bash
# Differential test for shared `canvas_db::grade_calculator` against Rails'
# `GradeCalculator` and `LatePolicy` over 7 fixture courses on slot SLOT (default 3).
set -euo pipefail
cd "$(dirname "$0")/../../.."

slot=${SLOT:-3}
db=canvas_test_$slot
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
out=tmp/gradebook-calc-diff
mkdir -p "$out"

# Build the Rust driver binary
(cd rust && CARGO_TARGET_DIR=/scratch/cargo/gradebook mise exec rust@stable -- \
  cargo build --quiet -p canvas-jobs --example grade_calc_run)
bin=/scratch/cargo/gradebook/debug/examples/grade_calc_run

# Get Postgres host/password for host-side Rust binary
pg_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
pg_pw=$(docker exec "$web" printenv POSTGRES_PASSWORD)
db_url="postgres://postgres:${pg_pw}@${pg_ip}:5432/${db}"

# Seed fixture courses and capture Rails' scores
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="$db" \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/gradebook/grade_calc_diff.rb seed" \
  2>&1 | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' | tee "$out/seed.log" \
  | grep '^DIFF_DATA=' | sed 's/^DIFF_DATA=//' > "$out/data.json"

# Run Rust GradeCalculator on every seeded course
course_ids=$(python3 -c '
import json
d = json.load(open("'"$out/data.json"'"))
for c in d["cases"]:
    print(c["course_id"], ",".join(str(u) for u in c["user_ids"]))
' | while read -r cid uids; do
  DATABASE_URL="$db_url" "$bin" "$cid" "$uids"
  echo -n "$cid,"
done | sed 's/,$//')

# Snapshot Rust's scores via Rails
docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((slot + 1)) -e CANVAS_DATABASE_TEST="$db" \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/gradebook/grade_calc_diff.rb snapshot $course_ids" \
  2>&1 | grep -v -e 'DEPRECATION WARNING' -e 'level=warning' \
  | grep '^SNAPSHOT=' | sed 's/^SNAPSHOT=//' > "$out/rust.json"

# Compare Rails vs Rust (scores + score_metadata + LatePolicy math)
python3 - "$out/data.json" "$out/rust.json" "$bin" <<'PY'
import json, subprocess, sys

data = json.load(open(sys.argv[1]))
rust_snap = json.load(open(sys.argv[2]))
bin_path = sys.argv[3]

total_cases = 0
passed_cases = 0
total_rows = 0

for c in data["cases"]:
    total_cases += 1
    cid = str(c["course_id"])
    name = c["name"]
    r_rows = data["rails"][cid]
    u_rows = rust_snap[cid]
    total_rows += len(r_rows)
    if r_rows == u_rows:
        passed_cases += 1
        print(f"PASS {name} (course={cid}, {len(r_rows)} score rows identical)")
    else:
        print(f"FAIL {name} (course={cid}):")
        print("  RAILS:", json.dumps(r_rows, indent=2))
        print("  RUST: ", json.dumps(u_rows, indent=2))

lp_pass = 0
lp_total = len(data["late_policy"])
for i, v in enumerate(data["late_policy"]):
    a = v["args"]
    cmd = [
        bin_path, "--late-policy",
        str(a[0]).lower(), str(a[1]), str(a[2]),
        str(a[3]).lower(), str(a[4]),
        "nil" if a[5] is None else str(a[5]),
        str(a[6]), str(a[7]), str(a[8]), str(a[9]),
    ]
    out = subprocess.check_output(cmd, text=True).strip().split()
    r_pd, r_pfm = float(out[0]), float(out[1])
    if abs(r_pd - v["points_deducted"]) < 1e-6 and abs(r_pfm - v["points_for_missing"]) < 1e-6:
        lp_pass += 1
    else:
        print(f"FAIL late_policy[{i}]: rails=({v['points_deducted']}, {v['points_for_missing']}) rust=({r_pd}, {r_pfm})")

print(f"\nGradeCalculator differential: {passed_cases}/{total_cases} courses ({total_rows} score rows), LatePolicy: {lp_pass}/{lp_total} vectors")
if passed_cases != total_cases or lp_pass != lp_total:
    sys.exit(1)
PY
