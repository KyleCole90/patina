#!/usr/bin/env bash
# Slot-9 isolated infra on the --internal network w32-jobs-tail-2-net (no outbound).
set -euo pipefail
P=${GATE_PREFIX:-w32-jobs-tail-2}
N=$P-net
slot=${GATE_SLOT:-9}
[[ "$slot" =~ ^[1-9][0-9]?$ ]] || exit 2
db=canvas_test_$slot
D=$(cd "$(dirname "$0")" && pwd)
if [[ ${1:-} == down ]]; then
  docker rm -f $P-pg $P-redis $P-fakes $P-smtp $P-rust $P-tii >/dev/null 2>&1 || true
  docker network rm $N >/dev/null 2>&1 || true
  exit
fi
mkdir -p "$D"/{mail,tmp,runs}
# The Rails image may run under a different UID.
chmod 1777 "$D/tmp"
docker network inspect $N >/dev/null 2>&1 || docker network create --internal --subnet 198.18.249.0/24 $N >/dev/null
[[ $(docker network inspect -f '{{.Internal}}' "$N") == true ]] || exit 1
docker run -d --rm --name $P-pg --network $N --ip 198.18.249.2 --network-alias postgres \
  -e POSTGRES_PASSWORD=sekret canvas-lms-postgres -c fsync=off -c synchronous_commit=off -c full_page_writes=off >/dev/null
docker run -d --rm --name $P-redis --network $N --ip 198.18.249.3 --network-alias redis redis:alpine redis-server --databases 32 >/dev/null
docker run -d --rm --name $P-fakes --network $N --ip 198.18.249.10 --network-alias fakes \
  -v $D/fakes_ext.py:/fake.py:ro --entrypoint python3 canvas-lms-web -u /fake.py >/dev/null
docker run -d --rm --name $P-smtp --network $N --ip 198.18.249.11 --network-alias smtp.fake.test \
  -v $D/fake_smtp.py:/fake_smtp.py:ro --user "$(id -u):$(id -g)" -v $D/mail:/mail python:3-alpine python3 -u /fake_smtp.py 1025 /mail >/dev/null
# gate CA: a cert for the legacy Turnitin API host; tls/bundle.crt (system CAs
# plus the gate CA) is SSL_CERT_FILE in the Rails and Rust containers
T=$D/tls; H=api.turnitin.fake.test
if [[ ! -f $T/bundle.crt ]]; then
  mkdir -p $T
  openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=w32 jobs-tail-2 gate CA" -keyout $T/ca.key -out $T/ca.crt 2>/dev/null
  openssl req -newkey rsa:2048 -nodes -subj "/CN=$H" -keyout $T/srv.key -out $T/srv.csr 2>/dev/null
  printf 'subjectAltName=DNS:%s\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' $H > $T/ext.cnf
  openssl x509 -req -in $T/srv.csr -CA $T/ca.crt -CAkey $T/ca.key -CAcreateserial -days 3650 -extfile $T/ext.cnf -out $T/srv.crt 2>/dev/null
  docker run --rm --network none --entrypoint cat canvas-lms-web /etc/ssl/certs/ca-certificates.crt > $T/bundle.crt
  cat $T/ca.crt >> $T/bundle.crt
  chmod 644 $T/srv.key
fi
docker run -d --rm --name $P-tii --network $N --ip 198.18.249.12 --network-alias $H \
  -v $D/fake_tii.py:/fake_tii.py:ro -v $T:/tls:ro python:3-alpine python3 -u /fake_tii.py /tls/srv.crt /tls/srv.key >/dev/null
# The image first starts a temporary Unix-socket-only server.
for _ in $(seq 120); do
  docker exec $P-pg pg_isready -h 127.0.0.1 -U postgres >/dev/null 2>&1 && break
  sleep 1
done
docker exec $P-pg psql -U postgres -qc "CREATE ROLE canvas_readonly_user LOGIN;"
docker exec $P-pg psql -U postgres -qc "CREATE DATABASE $db;"
docker exec canvas-lms-postgres-1 pg_dump -U postgres -d $db --schema-only --no-owner --no-acl \
  | docker exec -i $P-pg psql -U postgres -d $db -q -v ON_ERROR_STOP=1 >/dev/null
docker exec canvas-lms-postgres-1 pg_dump -U postgres -d $db --data-only --disable-triggers \
  -t public.schema_migrations -t public.ar_internal_metadata -t public.switchman_shards \
  | docker exec -i $P-pg psql -U postgres -d $db -q -v ON_ERROR_STOP=1 >/dev/null
# A new database has different seed rows and partition state.
rm -f "$D/world.sql" "$D"/runs/*.sql
echo INFRA_UP
