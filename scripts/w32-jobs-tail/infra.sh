#!/usr/bin/env bash
# Slot-16 isolated infra on the --internal network w31-jobs-gates-net (no outbound).
set -euo pipefail
N=w32-jobs-tail-net; D=/scratch/wave32/jobs-tail/gate; P=w32-jobs-tail
if [[ ${1:-} == down ]]; then
  docker rm -f $P-pg $P-redis $P-fakes $P-smtp $P-rust $P-tii >/dev/null 2>&1 || true
  docker network rm $N >/dev/null 2>&1 || true
  exit
fi
docker network inspect $N >/dev/null 2>&1 || docker network create --internal --subnet 198.18.249.0/24 $N >/dev/null
docker run -d --rm --name $P-pg --network $N --ip 198.18.249.2 --network-alias postgres \
  -e POSTGRES_PASSWORD=sekret canvas-lms-postgres -c fsync=off -c synchronous_commit=off -c full_page_writes=off >/dev/null
docker run -d --rm --name $P-redis --network $N --ip 198.18.249.3 --network-alias redis redis:alpine redis-server --databases 32 >/dev/null
docker run -d --rm --name $P-fakes --network $N --ip 198.18.249.10 --network-alias fakes \
  -v $D/fakes_ext.py:/fake.py:ro --entrypoint python3 canvas-lms-web -u /fake.py >/dev/null
docker run -d --rm --name $P-smtp --network $N --ip 198.18.249.11 --network-alias smtp.fake.test \
  -v $D/fake_smtp.py:/fake_smtp.py:ro -v $D/mail:/mail python:3-alpine python3 -u /fake_smtp.py 1025 /mail >/dev/null
docker run -d --rm --name $P-tii --network $N --ip 198.18.249.12 \
  -v $D/fake_tii.py:/fake_tii.py:ro python:3-alpine python3 -u /fake_tii.py >/dev/null
for _ in $(seq 60); do docker exec $P-pg pg_isready -U postgres >/dev/null 2>&1 && break; sleep 1; done
sleep 2
docker exec $P-pg psql -U postgres -qc "CREATE ROLE canvas_readonly_user LOGIN;"
docker exec $P-pg psql -U postgres -qc "CREATE DATABASE canvas_test_9;"
docker exec canvas-lms-postgres-1 pg_dump -U postgres -d canvas_test_9 --schema-only --no-owner --no-acl \
  | docker exec -i $P-pg psql -U postgres -d canvas_test_9 -q -v ON_ERROR_STOP=1 >/dev/null
docker exec canvas-lms-postgres-1 pg_dump -U postgres -d canvas_test_9 --data-only --disable-triggers \
  -t public.schema_migrations -t public.ar_internal_metadata -t public.switchman_shards \
  | docker exec -i $P-pg psql -U postgres -d canvas_test_9 -q -v ON_ERROR_STOP=1 >/dev/null
echo INFRA_UP
