#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-3}"
WT="${WT:-/scratch/wt/graphql-dashboard}"
CLEAN_BIN="${CLEAN_BIN:-tmp/canvas-server-graphql-dashboard-final}"
NEG_BIN="tmp/canvas-server-graphql-dashboard-neg"
OUT="tmp/graphql-dashboard-gate4"
mkdir -p "${OUT}"

TARGET_FILE="${WT}/rust/crates/web/src/routes/graphql/ops_dashboard.rs"
SPEC_ARG="$(rust/scripts/suite-args.sh spec/selenium/widget_dashboard/student_experience/dashboard_announcements_spec.rb)"

cleanup() {
  git -C "${WT}" checkout -- rust/crates/web/src/routes/graphql/ops_dashboard.rs 2>/dev/null || true
}
trap cleanup EXIT

echo "=== Gate 4: Break GetUserAnnouncements in ${WT} ==="
python3 - <<PY
p = "${TARGET_FILE}"
s = open(p).read()
needle = '    let mut conn = Map::new();\n    conn.insert("nodes".into(), Value::Array(nodes_json));\n    conn.insert("pageInfo".into(), Value::Object(page_info));\n    if include_typename {\n        conn.insert(\n            "__typename".into(),\n            Value::String("DiscussionParticipantConnection".into()),\n        );\n    }'
repl = '    let _ = nodes_json;\n    let mut conn = Map::new();\n    conn.insert("nodes".into(), Value::Array(Vec::new()));\n    conn.insert("pageInfo".into(), Value::Object(page_info));\n    if include_typename {\n        conn.insert(\n            "__typename".into(),\n            Value::String("DiscussionParticipantConnection".into()),\n        );\n    }'
assert needle in s, "needle not found"
assert s.count(needle) == 1, f"expected 1 match, got {s.count(needle)}"
open(p, "w").write(s.replace(needle, repl, 1))
PY

(
  cd "${WT}/rust"
  CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
    CARGO_TARGET_DIR=/scratch/cargo/graphql-dashboard mise exec rust@stable -- \
    cargo build --quiet --release --target x86_64-unknown-linux-musl -p canvas-server
)
cp /scratch/cargo/graphql-dashboard/x86_64-unknown-linux-musl/release/canvas-server "${NEG_BIN}"

echo "=== Gate 4: Run dashboard_announcements_spec.rb against broken binary (expect FAIL) ==="
set +e
SLOT="${SLOT}" CANVAS_RUST_BIN="${NEG_BIN}" OUT="${OUT}" \
  rust/scripts/both-modes.sh --only rust "${SPEC_ARG}"
NEG_RC=$?
set -e
echo "Negative control exit code: ${NEG_RC} (expected non-zero)"
grep -E "examples,|Failed examples:|rspec " "${OUT}/rust-dashboard_announcements_spec.log" || true

echo "=== Gate 4: Revert worktree and verify clean binary passes ==="
git -C "${WT}" checkout -- rust/crates/web/src/routes/graphql/ops_dashboard.rs
rm -f "${NEG_BIN}"
SLOT="${SLOT}" CANVAS_RUST_BIN="${CLEAN_BIN}" OUT="${OUT}/restored" \
  rust/scripts/both-modes.sh --only rust "${SPEC_ARG}"
echo "=== Gate 4 COMPLETE ==="
