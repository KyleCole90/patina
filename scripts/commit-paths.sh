#!/usr/bin/env bash
# Commit exactly the given working-tree paths on top of the current HEAD.
#   commit-paths.sh <message-file> <path>...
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
for p in "$@"; do
  [[ $p == rust/* ]] || { echo "commit-paths: $p is outside rust/; use git commit" >&2; exit 1; }
done
cd "$(git rev-parse --show-toplevel)"
queue=${COMMIT_QUEUE:-/scratch/wt/commit-queue}
guard=${COMMIT_GUARD:-rust/scripts/commit-guard.sh}
mkdir -p "$queue"
idx=$(mktemp /tmp/commit-paths.XXXXXX); trap 'rm -f "$idx" "$idx".*' EXIT

# snapshot: the paths' changes against HEAD, as `git diff --raw` lines
req=$(mktemp -d "$queue/req.$(date +%s%N).XXXX")
GIT_INDEX_FILE=$idx git read-tree HEAD || exit 1
GIT_INDEX_FILE=$idx git add -A -- "$@" || exit 1
GIT_INDEX_FILE=$idx git diff --cached --raw --no-abbrev --no-renames HEAD >"$req/changes" || exit 1
cp "$msg" "$req/msg"
touch "$req/ready"

# apply_req BASE REQ: print the tree of BASE plus REQ's changes
apply_req() {
  local i=$idx.apply
  rm -f "$i"; GIT_INDEX_FILE=$i git read-tree "$1" || return 1
  while read -r _ mode _ sha status path; do
    if [[ $status == D ]]; then
      GIT_INDEX_FILE=$i git update-index --force-remove -- "$path" || return 1
    else
      GIT_INDEX_FILE=$i git update-index --add --cacheinfo "$mode","$sha","$path" || return 1
    fi
  done < <(sed 's/^://' "$2/changes")
  GIT_INDEX_FILE=$i git write-tree
}
# stack BASE REQ...: commit each request on BASE in order; print the top
stack() {
  local base=$1 r tree; shift
  for r in "$@"; do
    tree=$(apply_req "$base" "$r") || return 1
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
  [[ $new == "$old" ]] || git update-ref -m "commit-paths: $(($#)) requests" HEAD "$new" "$old" || return 1
  for r in "$@"; do [[ -e $r/sha ]] && mv "$r/sha" "$r/ok"; done
  return 0
}

exec 9>"${COMMIT_LOCK:-/scratch/wt/commit.lock}"
echo "commit-paths: waiting for the commit lock" >&2
flock 9
if [[ ! -e $req/ok && ! -e $req/fail && ! -e $req/nothing ]]; then
  mapfile -t pending < <(for r in "$queue"/req.*; do
    [[ -e $r/ready && ! -e $r/ok && ! -e $r/fail && ! -e $r/nothing ]] && echo "$r"; done | sort)
  head=$(git rev-parse HEAD)
  top=$(stack "$head" "${pending[@]}") || exit 1
  if [[ $top == "$head" ]] || "$guard" --commit "$top" "$head" 2>"$idx.why"; then
    land "$head" "$top" "${pending[@]}" || exit 1
  elif (( ${#pending[@]} == 1 )); then
    rm -f "${pending[0]}/sha"; cp "$idx.why" "${pending[0]}/why"; touch "${pending[0]}/fail"
  else
    echo "commit-paths: the stack of ${#pending[@]} failed its guard; landing them one at a time" >&2
    for r in "${pending[@]}"; do
      [[ -e $r/nothing ]] && continue
      head=$(git rev-parse HEAD)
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
  echo "commit-paths: refused; your change does not build on HEAD (see above)" >&2
  rm -rf "$req"; exit 1
fi
