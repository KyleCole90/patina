#!/usr/bin/env bash
# Counts the Rust server's served="rust" vs served="proxy" lines for the
# accessibility routes, and the top fallback reasons, from its docker log.
# Usage: rust/scripts/accessibility/served.sh [container] [--since <docker time>]
set -euo pipefail
name=${1:-canvas-rust-test-server-7}; shift || true
docker logs "$@" "$name" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' \
  | grep -E 'path="/courses/[^/"]+/accessibility' \
  | awk '
    /served="rust"/  { route=$0; sub(/.*path="\/courses\/[^\/]+/, "", route); sub(/".*/, "", route); gsub(/\/[0-9]+$/, "/:id", route); m=$0; sub(/.*method=/, "", m); sub(/ .*/, "", m); rust[m " " route]++; next }
    /served="proxy"/ { route=$0; sub(/.*path="\/courses\/[^\/]+/, "", route); sub(/".*/, "", route); gsub(/\/[0-9]+$/, "/:id", route); m=$0; sub(/.*method=/, "", m); sub(/ .*/, "", m); proxy[m " " route]++; next }
    /fallback=/      { r=$0; sub(/.*fallback="/, "", r); sub(/".*/, "", r); why[r]++ }
    END {
      for (k in rust)  printf "rust  %5d  %s\n", rust[k], k
      for (k in proxy) printf "proxy %5d  %s\n", proxy[k], k
      for (k in why)   printf "why   %5d  %s\n", why[k], k
    }' | sort -k1,1 -k2,2nr
