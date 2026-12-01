#!/usr/bin/env bash
# Gate 1: router 404 with a Bearer token, SLOT (default 3).
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-3}
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
TOKEN=$(docker exec -i -e RAILS_ENV=test -e DISABLE_SPRING=1 -e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT "$web" \
  bash -c "cd /usr/src/app && bin/rails runner -" <<'RUBY' 2>&1 | grep '^TOKEN=' | cut -d= -f2
u = User.create!(name: "NF #{SecureRandom.hex(3)}")
u.pseudonyms.create!(unique_id: "nf_#{SecureRandom.hex(4)}@example.com", account: Account.default)
puts "TOKEN=#{u.access_tokens.create!(purpose: "nf").full_token}"
RUBY
)
[[ -n $TOKEN ]] || { echo "setup failed" >&2; exit 1; }
python3 -u rust/scripts/lti13/nf_diff.py "http://$(ip canvas-test-server-$SLOT):3000" "http://$(ip canvas-rust-test-server-$SLOT):3000" "canvas_test_$SLOT" "$TOKEN"
