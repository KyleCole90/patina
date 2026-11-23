#!/usr/bin/env bash
# Rebuild rust/docs/route-actions.tsv and route-spec-files.tsv from the
# traffic log, and print the group table and landing curve used in
# rust/docs/route-groups.md. Needs the canvas-lms-web-1 container for
# Rails route recognition. Edit groups.rb to regroup, then rerun.
set -euo pipefail
cd "$(dirname "$0")/../../.."
here=rust/scripts/route-groups
export WORK=${WORK:-/tmp/route-groups}
mkdir -p "$WORK"
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
tail -q -n +2 rust/oracle/traffic/*.tsv > "$WORK/traffic.tsv"
sed 's/\[.*//' rust/oracle/check-suite.txt | sort | uniq -c | awk '{print $2"\t"$1}' > "$WORK/suite_files.tsv"
cut -f3,4 "$WORK/traffic.tsv" | awk -F'\t' '{sub(/\?.*/,"",$2); print $1"\t"$2}' | sort -u > "$WORK/uniq.tsv"
docker cp "$here/recognize.rb" "$web:/tmp/recognize.rb"
docker cp "$here/models.rb" "$web:/tmp/models.rb"
docker cp "$WORK/uniq.tsv" "$web:/tmp/uniq.tsv"
run() { docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 "$web" bash -c "cd /usr/src/app && bin/rails runner 'load \"$1\"' $2" 2>/dev/null; }
run /tmp/recognize.rb "< /tmp/uniq.tsv" > "$WORK/recognized.tsv"
run /tmp/models.rb "" > "$WORK/models.tsv"
ruby "$here/aggregate.rb" > "$WORK/controllers.tsv"
CODE=1 ruby "$here/analyze.rb" > /dev/null 2> "$WORK/shared-code.txt"
cp "$WORK/analysis.bin" "$WORK/code.bin"
ruby "$here/analyze.rb" > /dev/null 2> "$WORK/shared-raw.txt"
ruby "$here/emit.rb" > "$WORK/group-details.txt"
ruby "$here/table.rb"
echo; echo "shared, raw: $(cat "$WORK/shared-raw.txt")"; echo "shared, code: $(cat "$WORK/shared-code.txt")"
echo; echo "landing order: step, group, check-suite examples covered, percent"
ruby "$here/order.rb"
