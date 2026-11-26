#!/usr/bin/env bash
# Commit exactly the given working-tree paths on top of the current HEAD,
# using a private index rebuilt from HEAD on every attempt, so a stale
# shared index can never revert other workers' commits.
#   commit-paths.sh <message-file> <path>...
set -u
msg=$1; shift
idx=$(mktemp /tmp/commit-paths.XXXXXX); trap 'rm -f "$idx"' EXIT
for attempt in $(seq 1 120); do
  rm -f "$idx"
  GIT_INDEX_FILE=$idx git read-tree HEAD || exit 1
  GIT_INDEX_FILE=$idx git add -A -- "$@" || exit 1
  if GIT_INDEX_FILE=$idx git diff --cached --quiet HEAD; then echo "nothing to commit"; exit 0; fi
  if GIT_INDEX_FILE=$idx git commit -q -F "$msg"; then
    git log --oneline -1
    # Best effort: sync the shared index for these paths so a later
    # shared-index commit does not undo this one.
    for _ in $(seq 1 60); do git reset -q -- "$@" 2>/dev/null && break; sleep 5; done
    exit 0
  fi
  sleep 20
done
exit 1
