#!/usr/bin/env bash
# Start the w25-other fake services (fakes.py) and attach the slot's servers.
# fakes.sh up: CA + cert, network w25o-fakes (198.18.16.0/24, outside
# CanvasHttp's blocked ranges), container w25o-fakes with one alias per host.
# fakes.sh attach NAME...: connect containers to the network.
# fakes.sh log: the requests the fakes received.
set -euo pipefail
d="$(cd "$(dirname "$0")" && pwd)"
state=/scratch/wave25/other/fakes
hosts=(api.abconnect.certicaconnect.com outcomes.fake.test api.turnitin.fake.test vericite.fake.test)
mkdir -p "$state"
case "${1:-up}" in
up)
  if [[ ! -f $state/ca.crt ]]; then
    openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=w25o gate CA" \
      -keyout "$state/ca.key" -out "$state/ca.crt" 2>/dev/null
    san=$(printf 'DNS:%s,' "${hosts[@]}"); san=${san%,}
    openssl req -newkey rsa:2048 -nodes -subj "/CN=${hosts[0]}" -keyout "$state/srv.key" -out "$state/srv.csr" 2>/dev/null
    printf 'subjectAltName=%s\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' "$san" > "$state/ext.cnf"
    openssl x509 -req -in "$state/srv.csr" -CA "$state/ca.crt" -CAkey "$state/ca.key" -CAcreateserial \
      -days 3650 -extfile "$state/ext.cnf" -out "$state/srv.crt" 2>/dev/null
    docker run --rm canvas-lms-web:latest cat /etc/ssl/certs/ca-certificates.crt > "$state/bundle.crt"
    cat "$state/ca.crt" >> "$state/bundle.crt"
  fi
  docker network inspect w25o-fakes >/dev/null 2>&1 ||
    docker network create --subnet 198.18.16.0/24 w25o-fakes >/dev/null
  docker rm -f w25o-fakes >/dev/null 2>&1 || true
  aliases=(); for h in "${hosts[@]}"; do aliases+=(--network-alias "$h"); done
  docker run -d --name w25o-fakes --network w25o-fakes "${aliases[@]}" \
    -v "$d/fakes.py:/fakes.py:ro" -v "$state:/state:ro" python:3-alpine \
    python3 -u /fakes.py /state/srv.crt /state/srv.key >/dev/null
  ;;
attach)
  shift
  for n in "$@"; do docker network connect w25o-fakes "$n" 2>/dev/null || true; done
  ;;
log) docker exec w25o-fakes cat /tmp/requests.log ;;
clear) docker exec w25o-fakes rm -f /tmp/requests.log ;;
down)
  docker rm -f w25o-fakes >/dev/null 2>&1 || true
  docker network rm w25o-fakes >/dev/null 2>&1 || true
  ;;
esac
