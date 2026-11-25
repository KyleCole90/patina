#!/usr/bin/env bash
set -euo pipefail

SLOT="${SLOT:-1}"
BIN="${CANVAS_RUST_BIN:-tmp/canvas-server-gqlmod-a}"
OUT="${OUT:-tmp/graphql-modules-gate2}"
MODES="${MODES:-external rust}"
mkdir -p "${OUT}"

SINCE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "GATE2_SINCE=${SINCE}" > "${OUT}/since.txt"
echo "Gate 2 (${MODES}) starting at ${SINCE} with bin=${BIN} on slot=${SLOT}"

mapfile -t ARGS < <(rust/scripts/suite-args.sh "$@")

SLOT="${SLOT}" CANVAS_RUST_BIN="${BIN}" OUT="${OUT}" \
  rust/scripts/both-modes.sh --only "${MODES}" "${ARGS[@]}"

if [[ " ${MODES} " == *" rust "* ]]; then
  echo "=== Gate 3: Rust server served breakdown for /api/graphql since ${SINCE} ==="
  docker logs --since "${SINCE}" "canvas-rust-test-server-${SLOT}" > "${OUT}/rust-server.log" 2>&1
  sed -r 's/\x1b\[[0-9;]*m//g' "${OUT}/rust-server.log" \
    | grep -E 'served=.*path="/api/graphql"' \
    | awk '{
        served=""; op="";
        for (i=1; i<=NF; i++) {
          if ($i ~ /^served=/) served=$i;
          if ($i ~ /^operationName=/) op=$i;
        }
        print served, op;
      }' \
    | sort | uniq -c | sort -nr

  echo "=== Top fallback reasons on /api/graphql since ${SINCE} ==="
  sed -r 's/\x1b\[[0-9;]*m//g' "${OUT}/rust-server.log" \
    | grep -E 'fallback=.*path="/api/graphql"' \
    | sed -E 's/.*fallback="([^"]+)".*/\1/' \
    | sort | uniq -c | sort -nr | head -n 30 || true
fi
