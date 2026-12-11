#!/usr/bin/env bash
# probe.sh SEEDJSON WHO METHOD PATH [curl args...]: one request to Rails (and Rust if RUST=1) on slot 15
s=$1; who=$2; m=$3; p=$4; shift 4
root=$(jq -r .root "$s"); pid=$(jq -r ".${who}_p // empty" "$s")
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$1"; }
for c in canvas-test-server-15 ${RUST:+canvas-rust-test-server-15}; do
  echo "== $c"
  curl -s -i -X "$m" "http://$(ip $c):3000$p" -H 'Host: www.example.com' -H "X-Canvas-Test-Domain-Root-Account: $root" \
    ${pid:+-H "X-Canvas-Test-Pseudonym: $pid"} -H 'X-Canvas-Test-Now: 2026-12-09T12:00:00.000000Z' -H 'X-Canvas-Test-Time-Frozen: 1' -H 'X-Canvas-Test-Forgery: 0' "$@" | head -c ${MAX:-1500}; echo
done
