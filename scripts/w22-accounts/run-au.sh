#!/usr/bin/env bash
# Gate 1 for the admin notices: run.sh admins seed_au.rb, with Rails
# restarted around it. Rails caches the notifications by name per process
# (`BroadcastPolicy.notification_finder`), so it needs a restart once they
# exist, and another afterwards so other sets don't see them.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
SLOT=${SLOT:-17}
c=canvas-test-server-$SLOT
wait_up() {
  until curl -s -o /dev/null "http://$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$c"):3000/health_check"; do sleep 3; done
}
seed=${SEED:-seed_au.rb}
docker exec -i -e DISABLE_SPRING=1 "$c" bundle exec rails runner - < "$d/$seed" >/dev/null 2>&1
docker restart "$c" >/dev/null && wait_up
status=0
"$d/run.sh" "${1:-admins}" "$seed" || status=$?
docker restart "$c" >/dev/null && wait_up
exit $status
