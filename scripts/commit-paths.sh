#!/usr/bin/env bash
# Commit exactly the given working-tree paths on top of the current HEAD.
#   commit-paths.sh <message-file> <path>...
# Paths under rust/ only: the commit object is built from a private index,
# checked by commit-guard.sh while no git lock is held, then published with a
# compare-and-swap on HEAD. Commits take turns on /scratch/wt/commit.lock:
# guards share one cargo target dir anyway, and without turns a slow guard
# kept losing the race to HEAD and rebuilding forever. git itself stays
# unlocked while a guard builds, and the shared index is never read, so a
# commit can't revert another worker's work.
set -u
msg=$1; shift
for p in "$@"; do
  [[ $p == rust/* ]] || { echo "commit-paths: $p is outside rust/; use git commit" >&2; exit 1; }
done
cd "$(git rev-parse --show-toplevel)"
idx=$(mktemp /tmp/commit-paths.XXXXXX); trap 'rm -f "$idx"' EXIT
exec 9>/scratch/wt/commit.lock
echo "commit-paths: waiting for the commit lock" >&2
flock 9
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
