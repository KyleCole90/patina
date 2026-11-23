#!/usr/bin/env bash
# Gate 3 for the chrome group: from the slot's Rust server log between two
# UTC times, count responses Rust served vs proxied for the chrome paths,
# and the fallback reasons. Usage: served.sh SINCE UNTIL  (SLOT=n, default 4)
set -euo pipefail
paths='release_notes/(unread_count|latest)|conversations/unread_count|content_shares/unread_count|/post_message_forwarding|/help_links|microfrontends|error_reports|canvas_career_validation|/plugins/'
docker logs --since "$1" --until "$2" "canvas-rust-test-server-${SLOT:-4}" 2>&1 |
  sed 's/\x1b\[[0-9;]*m//g' | grep -E "path=\"[^\"]*($paths)" |
  sed -E 's#path="([^"]*)".*#\1#; s#/[0-9]+/#/:id/#g; s#.*(served="[a-z]+"|fallback="[^"]*").* (method=[A-Z]+) (.*)#\1 \2 \3#' |
  sort | uniq -c | sort -rn
