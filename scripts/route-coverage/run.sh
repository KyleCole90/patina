#!/usr/bin/env bash
# Rebuild rust/oracle/route-coverage.tsv: every Rails route, whether the
# Rust router registers it, its check-suite hits, its cp proxied hits and
# a rough real-traffic tier. Rerun at each checkpoint:
#   PROXIED_DIR=rust/runs/cp16-rust/traffic rust/scripts/route-coverage/run.sh
set -euo pipefail
cd "$(dirname "$0")/../../.."
here=rust/scripts/route-coverage
work=${WORK:-/tmp/route-coverage}; mkdir -p "$work"
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
proxied=${PROXIED_DIR:-rust/runs/cp15-rust/traffic}
# rust/runs/cpN-rust/traffic -> rust/oracle/checkpoints/cpN-ids/unregistered.txt
run=$(basename "$(dirname "$proxied")")
unregistered=rust/oracle/checkpoints/${run%-rust}-ids/unregistered.txt
rails() { docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 "$web" bash -c "cd /usr/src/app && bin/rails runner 'load \"$1\"'" 2>/dev/null; }
docker cp "$here/rails_routes.rb" "$web:/tmp/rc_rails_routes.rb"
docker cp rust/scripts/route-groups/recognize.rb "$web:/tmp/rc_recognize.rb"
rails /tmp/rc_rails_routes.rb < /dev/null > "$work/rails.tsv"
uniq_paths() { tail -q -n +2 "$@" | cut -f3,4 | awk -F'\t' '{sub(/\?.*/,"",$2); print $1"\t"$2}'; }
uniq_paths rust/oracle/traffic/*.tsv > "$work/suite_raw.tsv"
uniq_paths "$proxied"/*.tsv > "$work/proxied_raw.tsv"
sort -u "$work/suite_raw.tsv" "$work/proxied_raw.tsv" | rails /tmp/rc_recognize.rb > "$work/recognized.tsv"
python3 "$here/rust_routes.py" rust/crates/web*/src > "$work/rust.tsv"
python3 "$here/join.py" "$work" "$unregistered" > rust/oracle/route-coverage.tsv
python3 "$here/join.py" --summary "$work" "$unregistered"
