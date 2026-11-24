#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-5}"
WT="${WT:-/scratch/wt/graphql-inbox-outcomes}"
CLEAN_BIN="${CLEAN_BIN:-tmp/canvas-server-graphql-inbox-outcomes}"
NEG_BIN="tmp/canvas-server-graphql-inbox-outcomes-neg"
OUT="tmp/gio-gate4"
mkdir -p "${OUT}"

TARGET_FILE="${WT}/rust/crates/web/src/routes/graphql/ops_inbox_outcomes.rs"
SPEC_ARG="$(rust/scripts/suite-args.sh spec/selenium/rubrics/rubrics_index_spec.rb)"

cleanup() {
  cp rust/crates/web/src/routes/graphql/ops_inbox_outcomes.rs "${TARGET_FILE}" 2>/dev/null || true
}
trap cleanup EXIT

echo "=== Gate 4: Break CourseRubricsQuery in ${WT} ==="
python3 - <<PY
p = "${TARGET_FILE}"
s = open(p).read()
needle = '    conn.insert("nodes".into(), Value::Array(nodes));\n    conn.insert("pageInfo".into(), Value::Object(pi));\n    add_typename(&mut conn, apollo, "RubricConnection");'
repl = '    let _ = nodes;\n    conn.insert("nodes".into(), Value::Array(vec![]));\n    conn.insert("pageInfo".into(), Value::Object(pi));\n    add_typename(&mut conn, apollo, "RubricConnection");'
assert needle in s, "needle not found"
assert s.count(needle) == 1, f"expected 1 match, got {s.count(needle)}"
open(p, "w").write(s.replace(needle, repl, 1))
PY

(
  cd "${WT}/rust"
  CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 CARGO_INCREMENTAL=1 \
    CARGO_TARGET_DIR=/scratch/cargo/graphql-inbox-outcomes mise exec rust@stable -- \
    cargo build --release --target x86_64-unknown-linux-musl -p canvas-server
)
cp /scratch/cargo/graphql-inbox-outcomes/x86_64-unknown-linux-musl/release/canvas-server "${NEG_BIN}"

echo "=== Gate 4: Run rubrics_index_spec.rb against broken binary (expect FAIL) ==="
set +e
SLOT="${SLOT}" CANVAS_RUST_BIN="${NEG_BIN}" OUT="${OUT}" \
  rust/scripts/both-modes.sh --only rust "${SPEC_ARG}"
NEG_RC=$?
set -e
echo "Negative control exit code: ${NEG_RC} (expected non-zero)"
grep -E "examples,|Failed examples:|rspec " "${OUT}/rust-rubrics_index_spec.log" || true

echo "=== Gate 4: Restore worktree and verify clean binary passes ==="
cp rust/crates/web/src/routes/graphql/ops_inbox_outcomes.rs "${TARGET_FILE}"
rm -f "${NEG_BIN}"
SLOT="${SLOT}" CANVAS_RUST_BIN="${CLEAN_BIN}" OUT="${OUT}/restored" \
  rust/scripts/both-modes.sh --only rust "${SPEC_ARG}"
echo "=== Gate 4 COMPLETE ==="
