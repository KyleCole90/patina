#!/usr/bin/env bash
# Add one line to a shared registry file (a lib.rs or mod.rs module list, a
# workspace member list) and commit just that line, under a lock, so parallel
# workers never commit each other's unfinished edits.
#   register-line.sh <file> <line> [--after <existing line>]
# Refuses if the file already has uncommitted changes. Safe to rerun: a line
# that is already present is a no-op.
set -euo pipefail
file=$1 line=$2 after=${4:-}
cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
exec 9>/tmp/rust-port-register.lock
flock 9
grep -qxF -- "$line" "$file" && { echo "already present: $line"; exit 0; }
# Only a module line or a workspace member: this commit skips the compile
# guard, and a `use` re-export of a fn whose pub change hadn't landed broke
# HEAD in wave 12. Commit any other line with commit-paths.sh, which merges.
if ! [[ $line =~ ^[[:space:]]*(pub(\([a-z]+\))?[[:space:]]+)?mod[[:space:]]+[a-z0-9_]+\;$ || ( $(basename "$file") == Cargo.toml && $line =~ \"crates/ ) ]]; then
  echo "refusing: only mod lines and workspace members; commit '$line' with commit-paths.sh"; exit 1
fi
# A module line must point at a committed file, or the shared build breaks
# for every other worker until it lands.
if [[ $line =~ ^[[:space:]]*(pub(\([a-z]+\))?[[:space:]]+)?mod[[:space:]]+([a-z0-9_]+)\; ]]; then
  m=${BASH_REMATCH[3]} d=$(dirname "$file")
  [[ $(basename "$file") =~ ^(lib|mod|main)\.rs$ ]] || d="$d/$(basename "$file" .rs)"
  if ! git ls-files --error-unmatch "$d/$m.rs" >/dev/null 2>&1 && ! git ls-files --error-unmatch "$d/$m/mod.rs" >/dev/null 2>&1; then
    echo "refusing: commit $d/$m.rs (or $d/$m/mod.rs) first"; exit 1
  fi
fi
if ! git diff --quiet -- "$file" || ! git diff --cached --quiet -- "$file"; then
  echo "refusing: $file has uncommitted changes"; git diff --stat -- "$file"; exit 1
fi
# A workspace member must be a committed crate, for the same reason.
if [[ $(basename "$file") == Cargo.toml && $line =~ \"(crates/[a-z0-9_-]+)\" ]]; then
  c=${BASH_REMATCH[1]}
  git ls-files --error-unmatch "rust/$c/Cargo.toml" >/dev/null 2>&1 || { echo "refusing: commit rust/$c first"; exit 1; }
  [[ -z "$after" ]] && after=$(grep -E '^    "crates/' "$file" | tail -1)
fi
if [[ -n "$after" ]]; then
  grep -qxF -- "$after" "$file" || { echo "anchor not found: $after"; exit 1; }
  awk -v a="$after" -v l="$line" '{print} $0==a{print l}' "$file" >"$file.tmp" && mv "$file.tmp" "$file"
else
  printf '%s\n' "$line" >>"$file"
fi
git commit -q -m "register $(basename "$file"): ${line:0:40}

refs none
flag=none" --no-verify -- "$file"
echo "registered: $line"
