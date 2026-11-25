#!/usr/bin/env bash
# Gate 1 for users-accounts with enable_page_views on: non-GET and XHR
# requests don't write page views in Rails, so Rust serves them.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-11}
rails=canvas-test-server-$slot
rust=canvas-rust-test-server-$slot
pv() { docker exec -e DISABLE_SPRING=1 "$rails" bin/rails runner "$1" 2>/dev/null | tail -1; }
trap 'pv "Setting.remove(\"enable_page_views\"); puts :off" >/dev/null' EXIT
pv 'Setting.set("enable_page_views", "db"); puts :on'
setup=$(mktemp)
docker exec -e DISABLE_SPRING=1 "$rails" bin/rails runner rust/scripts/users-accounts/setup.rb 2>/dev/null \
  | grep '^GATE1_JSON:' | tail -1 | sed 's/^GATE1_JSON://' >"$setup"
before=$(pv 'puts PageView.count')
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
python3 -I rust/scripts/users-accounts/page_views.py "http://$(ip "$rails"):3000" "http://$(ip "$rust"):3000" "$setup"
echo "page_views rows before=$before after=$(pv 'puts PageView.count')"
rm -f "$setup"
