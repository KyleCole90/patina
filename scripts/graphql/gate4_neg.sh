#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-2}"
WT="${WT:-/scratch/wt/graphql}"
CLEAN_BIN="${CLEAN_BIN:-tmp/canvas-server-graphql-final}"
NEG_BIN="tmp/canvas-server-graphql-neg"
OUT="tmp/graphql-gate4"
mkdir -p "${OUT}"

TARGET_FILE="${WT}/rust/crates/web/src/routes/graphql/ops_modules.rs"
SPEC_ARG="$(rust/scripts/suite-args.sh spec/selenium/context_modules_v2/teachers/blueprint_modules_spec.rb)"

cleanup() {
  git -C "${WT}" checkout -- rust/crates/web/src/routes/graphql/ops_modules.rs 2>/dev/null || true
}
trap cleanup EXIT

echo "=== Gate 4: Break GetModulesQuery in ${WT} ==="
python3 - <<PY
p = "${TARGET_FILE}"
s = open(p).read()
needle = '    conn.insert("edges".into(), Value::Array(edges));\n    conn.insert(\n        "pageInfo".into(),\n        build_page_info_next(page.has_next_page, page.end_cursor),'
repl = '    let _ = edges;\n    conn.insert("edges".into(), Value::Array(vec![]));\n    conn.insert(\n        "pageInfo".into(),\n        build_page_info_next(page.has_next_page, page.end_cursor),'
assert needle in s, "needle not found"
assert s.count(needle) == 1, f"expected 1 match, got {s.count(needle)}"
open(p, "w").write(s.replace(needle, repl, 1))
PY

(
  cd "${WT}/rust"
  CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
    CARGO_TARGET_DIR=/scratch/cargo/graphql mise exec rust@stable -- \
    cargo build --release --target x86_64-unknown-linux-musl -p canvas-server
)
cp /scratch/cargo/graphql/x86_64-unknown-linux-musl/release/canvas-server "${NEG_BIN}"

echo "=== Gate 4: Run blueprint_modules_spec.rb against broken binary (expect FAIL) ==="
set +e
SLOT="${SLOT}" CANVAS_RUST_BIN="${NEG_BIN}" OUT="${OUT}" \
  rust/scripts/both-modes.sh --only rust "${SPEC_ARG}"
NEG_RC=$?
set -e
echo "Negative control exit code: ${NEG_RC} (expected non-zero)"
grep -E "examples,|Failed examples:|rspec " "${OUT}/rust-blueprint_modules_spec.log" || true

echo "=== Gate 4: Revert worktree and verify clean binary passes ==="
git -C "${WT}" checkout -- rust/crates/web/src/routes/graphql/ops_modules.rs
rm -f "${NEG_BIN}"
SLOT="${SLOT}" CANVAS_RUST_BIN="${CLEAN_BIN}" OUT="${OUT}/restored" \
  rust/scripts/both-modes.sh --only rust "${SPEC_ARG}"
echo "=== Gate 4 COMPLETE ==="
