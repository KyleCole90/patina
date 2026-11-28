#!/usr/bin/env bash
# Commit exactly the given working-tree paths on top of the current HEAD.
#   COMMIT_BASE=<sha> commit-paths.sh <message-file> <path>...
# COMMIT_BASE is the commit your copies of the paths are based on: your
# worktree's HEAD (`git -C <worktree> rev-parse HEAD`), or HEAD if you edited
# them in the shared checkout. Where HEAD changed a path since that base, the
# request is 3-way merged onto HEAD, and a conflict refuses the request. A
# whole-file copy from an older base used to revert other workers' commits
# silently: wave 12 restored 5467c0a64cd and 6958053fa4b by hand.
# Paths under rust/ only. The paths' current content is snapshotted into a
# request in $COMMIT_QUEUE, then requests take turns on $COMMIT_LOCK. Whoever
# holds the lock lands every pending request at once: one commit per request,
# stacked on HEAD, and one commit-guard.sh build of the top. A full guard
# build takes minutes under load, so one build per commit left 25 commits
# queued for an hour in wave 11. If the stack fails, the requests are guarded
# one at a time, so only a broken request is refused. The shared index is
# never read, so a commit can't revert another worker's work.
set -u
msg=$1; shift
[[ -f $msg ]] || { echo "commit-paths: message file $msg not found" >&2; exit 1; }
for p in "$@"; do
  [[ $p == rust/* ]] || { echo "commit-paths: $p is outside rust/; use git commit" >&2; exit 1; }
done
[[ -n ${COMMIT_BASE:-} ]] || { echo "commit-paths: set COMMIT_BASE to the commit your files are based on (git -C <worktree> rev-parse HEAD), or COMMIT_BASE=HEAD if you edited them in the shared checkout" >&2; exit 1; }
cd "$(git rev-parse --show-toplevel)"
# Land on the shared checkout's branch even when run from a linked worktree:
# there HEAD is the worktree's own, and wave 12 lost 3 queued requests that a
# worktree run stacked onto its detached HEAD before the worktree was removed.
tgt=$(git -C "$(git rev-parse --path-format=absolute --git-common-dir)/.." symbolic-ref -q HEAD) || { echo "commit-paths: the shared checkout is not on a branch" >&2; exit 1; }
base=$(git rev-parse --verify -q "$COMMIT_BASE^{commit}") || { echo "commit-paths: COMMIT_BASE $COMMIT_BASE is not a commit" >&2; exit 1; }
queue=${COMMIT_QUEUE:-/scratch/wt/commit-queue}
guard=${COMMIT_GUARD:-rust/scripts/commit-guard.sh}
mkdir -p "$queue"
idx=$(mktemp /tmp/commit-paths.XXXXXX); trap 'rm -f "$idx" "$idx".*' EXIT

# snapshot: the paths' changes against HEAD, as `git diff --raw` lines
req=$(mktemp -d "$queue/req.$(date +%s%N).XXXX")
GIT_INDEX_FILE=$idx git read-tree "$tgt" || exit 1
GIT_INDEX_FILE=$idx git add -A -- "$@" || exit 1
GIT_INDEX_FILE=$idx git diff --cached --raw --no-abbrev --no-renames "$tgt" >"$req/changes" || exit 1
cp "$msg" "$req/msg" || { rm -rf "$req"; exit 1; }
echo "$base" >"$req/base"
touch "$req/ready"

# blob REV PATH: the blob id of PATH at REV, or empty if it has none
blob() { git rev-parse -q --verify "$1:$2" 2>/dev/null; }
# apply_req BASE REQ: print the tree of BASE plus REQ's changes. A path that
# BASE changed since REQ's own base is 3-way merged; on a conflict this writes
# REQ/conflict and fails.
apply_req() {
  local i=$idx.apply b o t f
  rm -f "$i"; GIT_INDEX_FILE=$i git read-tree "$1" || return 1
  while read -r _ mode _ sha status path; do
    [[ $status == D ]] && t= || t=$sha
    if [[ -e $2/base ]]; then
      b=$(blob "$(cat "$2/base")" "$path"); o=$(blob "$1" "$path")
      if [[ $o != "$b" && $t != "$o" ]]; then
        [[ $t == "$b" ]] && continue   # only HEAD changed it: keep HEAD's
        if [[ -z $b || -z $o || -z $t ]]; then
          echo "commit-paths: $path was added or deleted on HEAD or by you since your base; rebase and retry" >>"$2/conflict"; return 1
        fi
        f=$idx.merge; git cat-file blob "$o" >"$f.o"; git cat-file blob "$b" >"$f.b"; git cat-file blob "$t" >"$f.t"
        if ! git merge-file -q -p "$f.o" "$f.b" "$f.t" >"$f.m"; then
          echo "commit-paths: $path conflicts with commits on HEAD since your base; rebase and retry" >>"$2/conflict"; return 1
        fi
        t=$(git hash-object -w "$f.m")
      fi
    fi
    if [[ -z $t ]]; then
      GIT_INDEX_FILE=$i git update-index --force-remove -- "$path" || return 1
    else
      GIT_INDEX_FILE=$i git update-index --add --cacheinfo "$mode","$t","$path" || return 1
    fi
  done < <(sed 's/^://' "$2/changes")
  GIT_INDEX_FILE=$i git write-tree
}
# stack BASE REQ...: commit each request on BASE in order; print the top
stack() {
  local base=$1 r tree; shift
  for r in "$@"; do
    if ! tree=$(apply_req "$base" "$r"); then
      [[ -e $r/conflict ]] || return 1
      mv "$r/conflict" "$r/why"; touch "$r/fail"; continue
    fi
    if [[ $tree == $(git rev-parse "$base^{tree}") ]]; then
      echo "nothing to commit" >"$r/result.tmp"; mv "$r/result.tmp" "$r/nothing"
      continue
    fi
    base=$(git commit-tree "$tree" -p "$base" -F "$r/msg") || return 1
    echo "$base" >"$r/sha"
  done
  echo "$base"
}
# land OLD NEW REQ...: move HEAD from OLD to NEW and mark REQs done
land() {
  local old=$1 new=$2 r; shift 2
  [[ $new == "$old" ]] || git update-ref -m "commit-paths: $(($#)) requests" "$tgt" "$new" "$old" || return 1
  for r in "$@"; do [[ -e $r/sha ]] && mv "$r/sha" "$r/ok"; done
  return 0
}

exec 9>"${COMMIT_LOCK:-/scratch/wt/commit.lock}"
echo "commit-paths: waiting for the commit lock" >&2
flock 9
if [[ ! -e $req/ok && ! -e $req/fail && ! -e $req/nothing ]]; then
  mapfile -t pending < <(for r in "$queue"/req.*; do
    [[ -e $r/ready && ! -e $r/ok && ! -e $r/fail && ! -e $r/nothing ]] && echo "$r"; done | sort)
  head=$(git rev-parse "$tgt")
  top=$(stack "$head" "${pending[@]}") || exit 1
  mapfile -t pending < <(for r in "${pending[@]}"; do [[ -e $r/fail ]] || echo "$r"; done)
  if [[ $top == "$head" ]] || "$guard" --commit "$top" "$head" 2>"$idx.why"; then
    land "$head" "$top" "${pending[@]}" || exit 1
  elif (( ${#pending[@]} == 1 )); then
    rm -f "${pending[0]}/sha"; cp "$idx.why" "${pending[0]}/why"; touch "${pending[0]}/fail"
  else
    echo "commit-paths: the stack of ${#pending[@]} failed its guard; landing them one at a time" >&2
    for r in "${pending[@]}"; do
      [[ -e $r/nothing || -e $r/fail ]] && continue
      head=$(git rev-parse "$tgt")
      one=$(stack "$head" "$r") || exit 1
      if [[ $one == "$head" ]] || "$guard" --commit "$one" "$head" 2>"$r/why"; then
        land "$head" "$one" "$r" || exit 1
      else
        rm -f "$r/sha"; touch "$r/fail"
      fi
    done
  fi
fi
flock -u 9

if [[ -e $req/ok ]]; then
  git log --oneline -1 "$(cat "$req/ok")"
  for _ in $(seq 1 60); do git reset -q -- "$@" 2>/dev/null && break; sleep 2; done
  rm -rf "$req"; exit 0
elif [[ -e $req/nothing ]]; then
  echo "nothing to commit"; rm -rf "$req"; exit 0
else
  [[ -s $req/why ]] && cat "$req/why" >&2
  echo "commit-paths: refused (see above)" >&2
  rm -rf "$req"; exit 1
fi
