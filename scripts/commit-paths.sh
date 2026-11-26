#!/usr/bin/env bash
# Commit exactly the given working-tree paths on top of the current HEAD.
#   commit-paths.sh <message-file> <path>...
# Paths under rust/ only: the commit object is built from a private index,
# checked by commit-guard.sh while no git lock is held, then published with a
# compare-and-swap on HEAD. If another commit landed meanwhile, it rebuilds on
# the new HEAD and checks again (cargo is incremental, so a retry is cheap).
# Committing this way never holds index.lock during the build, so workers no
# longer queue behind each other, and it never reads the shared index, so it
# can't revert another worker's commit.
set -u
msg=$1; shift
for p in "$@"; do
  [[ $p == rust/* ]] || { echo "commit-paths: $p is outside rust/; use git commit" >&2; exit 1; }
done
cd "$(git rev-parse --show-toplevel)"
idx=$(mktemp /tmp/commit-paths.XXXXXX); trap 'rm -f "$idx"' EXIT
for attempt in $(seq 1 30); do
  head=$(git rev-parse HEAD)
  rm -f "$idx"
  GIT_INDEX_FILE=$idx git read-tree "$head" || exit 1
  GIT_INDEX_FILE=$idx git add -A -- "$@" || exit 1
  tree=$(GIT_INDEX_FILE=$idx git write-tree) || exit 1
  [[ $tree == $(git rev-parse "$head^{tree}") ]] && { echo "nothing to commit"; exit 0; }
  sha=$(git commit-tree "$tree" -p "$head" -F "$msg") || exit 1
  rust/scripts/commit-guard.sh --commit "$sha" || exit 1
  if git update-ref -m "commit: $(head -1 "$msg")" HEAD "$sha" "$head" 2>/dev/null; then
    git log --oneline -1
    # drop the committed paths from the shared index's stale view
    for _ in $(seq 1 60); do git reset -q -- "$@" 2>/dev/null && break; sleep 2; done
    exit 0
  fi
  echo "commit-paths: HEAD moved, rebuilding on the new HEAD (attempt $attempt)" >&2
done
exit 1
