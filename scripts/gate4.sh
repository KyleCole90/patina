#!/usr/bin/env bash
# Gate 4 (negative control) without a second full build: apply a mutation,
# rebuild incrementally in the worker's own target dir, copy the mutant
# binary out under its own name, revert and rebuild, then run gate 1 on
# the mutant binary. The target dir's canvas-server is never left mutated.
#   CARGO_TARGET_DIR=/scratch/cargo/w17-<name> \
#     rust/scripts/gate4.sh MUTATION.patch GATE1_COMMAND [ARGS...]
# MUTATION.patch is a `git diff` (repo-relative) that breaks one handler.
# GATE1_COMMAND runs with CANVAS_RUST_BIN set to the mutant binary, so any
# gate-1 script that starts its server with rust-test-server.sh works.
# CANVAS_BUILD_PROFILE as in rust-test-server.sh (default gate).
set -euo pipefail
patch=$(realpath "${1:?usage: gate4.sh MUTATION.patch GATE1_COMMAND [ARGS...]}")
shift
(($#)) || { echo "gate4.sh: give the gate 1 command to run" >&2; exit 2; }
: "${CARGO_TARGET_DIR:?set CARGO_TARGET_DIR to your own stable target dir}"
cd "$(dirname "$0")/../.."
profile=${CANVAS_BUILD_PROFILE:-gate}
target=x86_64-unknown-linux-musl
out=$CARGO_TARGET_DIR/gate4
mkdir -p "$out"

build() {
  (cd rust && CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
    scripts/cargo-slot.sh nice mise exec rust@stable -- cargo build --quiet --profile "$profile" --target $target -p canvas-server)
}

git apply --check "$patch"
applied=
trap '[[ -z $applied ]] || git apply -R "$patch"' EXIT
git apply "$patch"; applied=1
echo "gate4 $(date +%T): building the mutant" >&2
build
# a new inode: the last mutant may still be running in the slot's server
rm -f "$out/canvas-server.mutant"
cp "$CARGO_TARGET_DIR/$target/$profile/canvas-server" "$out/canvas-server.mutant"
git apply -R "$patch"; applied=
echo "gate4 $(date +%T): rebuilding the reverted tree" >&2
build
echo "gate4 $(date +%T): running gate 1 on $out/canvas-server.mutant" >&2
CANVAS_RUST_BIN=$out/canvas-server.mutant "$@"
