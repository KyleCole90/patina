#!/usr/bin/env bash
# Slot-only configuration for Google Drive and signed InstAccess tests.
set -euo pipefail
slot=${SLOT:?set SLOT}
[[ $slot =~ ^[1-9][0-9]*$ && $slot != 8 ]]
d=$(cd "$(dirname "$0")" && pwd)
fake=$d/../fakes/google_drive.sh
creds=$(mktemp)
started_drive=0
stop_servers() {
  docker rm -f "canvas-test-server-$slot" "canvas-rust-test-server-$slot" >/dev/null 2>&1 || true
}
cleanup() {
  stop_servers
  rm -f "$creds"
  if [[ $started_drive == 1 ]]; then bash "$fake" --stop; fi
}
case ${1:-} in
  drive)
    trap cleanup EXIT
    stop_servers
    SERVICE_ARGS=$(bash "$fake")
    started_drive=1
    FAKE_IP=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "canvas-drive-fake-$slot")
    FAKE_HOST="oauth2.googleapis.com www.googleapis.com accounts.google.com"
    echo "fd00::1 $FAKE_HOST" >>"/scratch/wave26/drive-fake-$slot/hosts"
    export FAKE_HOST FAKE_IP
    ;;
  deleted)
    trap cleanup EXIT
    stop_servers
    echo 'inst_access_signature:' >"$creds"
    sed -nE 's/^ +((private_key|encryption_public_key): .*)/  \1/p' "$d/../../../config/vault_contents.yml.example" >>"$creds"
    chmod 644 "$creds"
    SERVICE_ARGS="-v $creds:/usr/src/app/config/credentials.test.yml:ro"
    ;;
  *) rm -f "$creds"; echo "usage: $0 drive|deleted" >&2; exit 2 ;;
esac
export SERVICE_ARGS
EXTRA_SEED="$1.rb" bash "$d/run.sh" "$1"
