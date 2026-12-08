#!/usr/bin/env bash
# Start canvas-rce-api as container NAME on the compose network, unless it
# is already running. Specs read RCE_HOST (stub_rcs_config), so pass the
# spec container `-e RCE_HOST=http://NAME`; without it the RCE fails to load
# ("Failed to fetch from the canvas-rce-api") and those examples fail in
# every mode. The secrets match the ones stub_rcs_config signs with.
# Usage: rust/scripts/rce-api.sh NAME
set -euo pipefail
name=${1:?usage: rce-api.sh NAME}
docker ps --format '{{.Names}}' | grep -qx "$name" && exit 0
network=$(docker inspect canvas-lms-postgres-1 -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}')
docker run -d --rm --init --name "$name" --network "$network" \
  -e HTTP_PROTOCOL_OVERRIDE=http -e PASSENGER_MIN_INSTANCES=1 -e PASSENGER_MAX_POOL_SIZE=2 \
  -e ECOSYSTEM_SECRET=astringthatisactually32byteslong -e ECOSYSTEM_KEY=astringthatisactually32byteslong \
  -e CIPHER_PASSWORD=TEMP_PASSWORD -e STATSD_HOST=127.0.0.1 -e STATSD_PORT=8125 \
  instructure/canvas-rce-api >/dev/null
