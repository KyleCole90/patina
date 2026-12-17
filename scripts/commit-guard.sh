#!/usr/bin/env bash
# Pre-commit guard for the Rust port: refuse a commit whose Rust changes don't
# build on their own. It checks HEAD plus exactly what is being committed, in
# a throwaway worktree, so code that only compiles with someone's uncommitted
# files can't land and break every other worker's build (wave 3 had three).
#   commit-guard.sh               hook mode: HEAD plus the staged diff
#   commit-guard.sh --commit SHA [BASE]  check an unpublished commit (or a
#                                 stack of them on BASE)
#                                 (commit-paths.sh, which holds no lock)
# Called from .git/hooks/pre-commit; a no-op when no Rust file changes.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
if [[ ${1:-} == --commit ]]; then
  sha=$2
  git diff --name-only "${3:-$sha^}" "$sha" | grep -qE '^rust/(crates/|Cargo\.toml)' || exit 0
else
  sha=
  git diff --cached --name-only | grep -qE '^rust/(crates/|Cargo\.toml)' || exit 0
  patch=$(mktemp /scratch/wt/guard-patch.XXXXXX)
  git diff --cached --binary >"$patch"
fi
# a linked worktree's hook gets GIT_DIR too, which would point the
# guard's own worktree at this index
unset GIT_INDEX_FILE GIT_DIR GIT_WORK_TREE
if [[ -n $sha ]]; then
  # one fixed worktree, taken in turns; its stable path keeps cargo's
  # build incremental between commits
  wt=/scratch/wt/guard-seq
  target=/scratch/cargo/guard
  exec 8>"$wt.lock"; flock 8
  [[ -e $wt/.git ]] || { rm -rf "$wt"; git worktree add -q --detach "$wt" "$sha"; }
  git -C "$wt" checkout -q -f --detach "$sha"
  git -C "$wt" clean -fdxq
else
  wt=$(mktemp -d /scratch/wt/guard.XXXXXX)
  # Hook runs check out an arbitrary (maybe old) HEAD with fresh mtimes.
  # Sharing guard-seq's target let them make cargo reuse stale crates
  # for guard-seq's older-mtime sources (wave 29 jobs-only-suite).
  target=/scratch/cargo/guard-hook
  trap 'rm -f "$patch"; git worktree remove --force "$wt" >/dev/null 2>&1; rm -rf "$wt"' EXIT
  git worktree add -q --detach "$wt" HEAD
  git -C "$wt" apply --index "$patch"
fi
cd "$wt/rust"
# Every queued commit waits on this build, so keep it cheap: normal
# priority (worker builds are niced) and no debug info (measured ~20s
# instead of ~100s per wave 10 commit). One shared target dir: cargo's
# lock queues concurrent guards instead of rebuilding per worker.
if ! out=$(CARGO_PROFILE_DEV_DEBUG=0 CARGO_TARGET_DIR=$target mise exec rust@stable -- \
  cargo test -q -p canvas-web -p canvas-web-graphql --lib -- table_tests introspection::tests 2>&1); then
  # introspection::tests: the stored IntrospectionQuery answer no longer
  # matches app/graphql (rerun rust/scripts/graphql-introspection/regen.sh)
  echo "commit-guard: HEAD plus this commit does not build, its route table collides, or the stored IntrospectionQuery answer is stale:" >&2
  echo "$out" | grep -E '^(error|warning: unused)|-->|panicked' | head -20 >&2
  echo "commit-guard: commit the files it depends on too, or fix it." >&2
  exit 1
fi
