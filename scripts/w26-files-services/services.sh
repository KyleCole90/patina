#!/usr/bin/env bash
# From a worktree with slot 5 reserved, run services.sh start, then
# run.sh, S3=1 run.sh and LINKED=1 run.sh. Finish with services.sh stop.
set -euo pipefail
d=$(cd "$(dirname "$0")" && pwd)
case ${1:-} in
  start)
    docker network create --internal --subnet 198.51.100.80/28 w26-instfs-5
    for service in instfs canvadocs bedrock s3; do
      docker run --rm -d --name "fake-$service-5" --network canvas-lms_default \
        -e INSTFS_SECRET=Z2F0ZTU= -e CANVADOCS_KEY=gate5 \
        -v "$d/../fakes/file_services.py:/fake.py:ro" python:3.12-slim python /fake.py "$service"
    done
    docker network connect --alias instfs-service-5 w26-instfs-5 fake-instfs-5
    ;;
  stop)
    docker rm -f canvas-test-server-5 canvas-rust-test-server-5 \
      fake-instfs-5 fake-bedrock-5 fake-canvadocs-5 fake-s3-5
    docker network rm w26-instfs-5
    ;;
  *) echo "usage: $0 start|stop" >&2; exit 2 ;;
esac
