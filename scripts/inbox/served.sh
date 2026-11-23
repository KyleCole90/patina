#!/usr/bin/env bash
# Gate 3 for the inbox group: from slot SLOT's Rust server log (default 5),
# count served="rust" vs served="proxy" for inbox paths (excluding chrome's
# conversations/unread_count) and top fallback reasons.
# Usage: rust/scripts/inbox/served.sh [docker logs args, e.g. --since 2026-...]
set -euo pipefail
name="canvas-rust-test-server-${SLOT:-5}"
docker logs "$@" "$name" 2>&1 | sed 's/\x1b\[[0-9;]*m//g' \
  | grep -E 'path="(/api/v1/conversations|/conversations(\.json)?|/api/v1/search/recipients|/search/recipients|/search/all_courses)([/?"]|$)' \
  | grep -vE 'path="/api/v1/conversations/unread_count(\.json)?"' \
  | awk '
    function norm(p) {
      sub(/\?.*$/, "", p)
      gsub(/\/[0-9]+\//, "/:id/", p)
      gsub(/\/[0-9]+$/, "/:id", p)
      return p
    }
    /served="rust"/ {
      p=$0; sub(/.*path="/, "", p); sub(/".*/, "", p)
      m=$0; sub(/.*method=/, "", m); sub(/ .*/, "", m)
      rust[m " " norm(p)]++
      total_rust++
      next
    }
    /served="proxy"/ {
      p=$0; sub(/.*path="/, "", p); sub(/".*/, "", p)
      m=$0; sub(/.*method=/, "", m); sub(/ .*/, "", m)
      proxy[m " " norm(p)]++
      total_proxy++
      next
    }
    /fallback="/ {
      r=$0; sub(/.*fallback="/, "", r); sub(/".*/, "", r)
      why[r]++
    }
    END {
      printf "TOTAL rust=%d proxy=%d\n", total_rust+0, total_proxy+0
      for (k in rust)  printf "rust  %5d  %s\n", rust[k], k
      for (k in proxy) printf "proxy %5d  %s\n", proxy[k], k
      for (k in why)   printf "why   %5d  %s\n", why[k], k
    }' | sort -k1,1 -k2,2nr
