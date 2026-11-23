#!/usr/bin/env bash
# Differential gate for canvas-a11y: runs Ruby's HtmlChecker (in the
# canvas-lms-web-1 container) and the Rust port on the same inputs and
# compares rule_id, element, path, form and order per input.
#   rust/scripts/a11y/check_diff.sh
# Env: A11Y_MANIFEST overrides the crate manifest cargo builds from.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
container=${A11Y_CONTAINER:-canvas-lms-web-1}
manifest=${A11Y_MANIFEST:-$repo/rust/crates/a11y/Cargo.toml}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

in_app=/usr/src/app/rust/scripts/a11y
docker exec "$container" bash -lc "cd /usr/src/app && ruby $in_app/build_cases.rb /tmp/a11y_cases.json \
  && RAILS_ENV=test CANVAS_DATABASE_TEST=canvas_test_2 bin/rails runner $in_app/ruby_check.rb /tmp/a11y_cases.json /tmp/a11y_ruby.json" >&2
docker cp -q "$container:/tmp/a11y_cases.json" "$work/cases.json"
docker cp -q "$container:/tmp/a11y_ruby.json" "$work/ruby.json"

CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/scratch/cargo/jobs} mise exec rust@stable -- \
  cargo run -q --manifest-path "$manifest" --example check_json <"$work/cases.json" >"$work/rust.json"

python3 -I - "$work/ruby.json" "$work/rust.json" <<'PY'
import json, sys

ruby = json.load(open(sys.argv[1]))
rust = {r["name"]: r for r in json.load(open(sys.argv[2]))}
same, unsupported, diffs = 0, [], []
for r in ruby:
    name, mine = r["name"], rust[r["name"]]
    if "unsupported" in mine:
        unsupported.append(f'{name}: {mine["unsupported"]} (ruby errors: {len(r["errors"])})')
        continue
    # json.dumps keeps key order and int-vs-float, so this compares order too.
    want = json.dumps(r["issues"], ensure_ascii=False)
    got = json.dumps(mine["issues"], ensure_ascii=False)
    if r["errors"]:
        diffs.append(f'{name}: ruby swallowed {r["errors"]} but rust answered')
    elif want == got:
        same += 1
    else:
        diffs.append(f"{name}:\n  ruby {want}\n  rust {got}")
compared = len(ruby) - len(unsupported)
print(f"{same} of {compared} identical; {len(unsupported)} unsupported of {len(ruby)} inputs")
for u in unsupported:
    print("unsupported", u)
for d in diffs:
    print("DIFF", d)
sys.exit(1 if diffs else 0)
PY
