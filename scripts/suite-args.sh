#!/usr/bin/env bash
# Print one rspec arg per spec file, `file[id,id,...]`, holding only that
# file's check-suite examples. Feed to both-modes.sh.
# Usage: rust/scripts/suite-args.sh spec/a_spec.rb ...  (or a route group: -g feature-flags)
set -euo pipefail
cd "$(dirname "$0")/../.."
suite=rust/oracle/check-suite.txt
if [[ "${1:-}" == "-g" ]]; then
  # every check-suite file that sends a request to the group
  mapfile -t files < <(awk -F'\t' -v g="$2" 'NR > 1 && ("," $4 ",") ~ ("," g ",") { print $1 }' rust/docs/route-spec-files.tsv)
else
  files=("$@")
fi
for f in "${files[@]}"; do
  ids=$(grep -F "$f[" "$suite" | sed -E 's/.*\[(.*)\]$/\1/' | paste -sd, -)
  [[ -n "$ids" ]] && echo "$f[$ids]"
done
