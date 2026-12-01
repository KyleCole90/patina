#!/usr/bin/env bash
# Gate 1, IntrospectionQuery. Usage: SLOT=n rust/scripts/graphql-introspection/http_diff.sh
# (with slot n's Rails and Rust test servers running)
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:?}
ip() { docker inspect "$1" -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}'; }
pids=$(docker exec -e DISABLE_SPRING=1 "canvas-test-server-$slot" bin/rails runner '
a = Account.default; t = SecureRandom.hex(6)
u1 = User.create!(name: "ia"); p1 = u1.pseudonyms.create!(unique_id: "ia#{t}@example.com", account: a); a.account_users.create!(user: u1)
u2 = User.create!(name: "is"); p2 = u2.pseudonyms.create!(unique_id: "is#{t}@example.com", account: a)
c = a.courses.create!(name: "intro", workflow_state: "available"); c.enroll_student(u2, enrollment_state: "active")
puts "#{p1.id} #{p2.id}"' | tail -1)
# shellcheck disable=SC2086
python3 rust/scripts/graphql-introspection/http_diff.py "http://$(ip "canvas-test-server-$slot"):3000" \
  "http://$(ip "canvas-rust-test-server-$slot"):3000" $pids
