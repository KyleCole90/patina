#!/usr/bin/env bash
# Chrome group HTTP parity on slot 4 (or SLOT=n): reseeds canvas_test_n
# with http_setup.rb, then runs http_diff.py inside the Rust server's
# container, where both servers resolve. Start both servers first. Runs
# twice: plain, then with the feedback help links and ada_chatbot on.
set -euo pipefail
cd "$(dirname "$0")/../../.."
n=${SLOT:-4}
key=$(awk '/jwt_encryption_keys:/ {getline; print $2; exit}' config/security.yml)
for variant in plain feedback; do
  echo "== $variant"
  setup=$(docker exec -e DISABLE_SPRING=1 "canvas-test-server-$n" bash -c \
    "cd /usr/src/app && bin/rails runner rust/scripts/chrome/http_setup.rb $variant" 2>/dev/null | tail -1)
  docker exec -i "canvas-rust-test-server-$n" python3 - "http://canvas-test-server-$n:3000" \
    http://localhost:3000 "$setup" "$key" < rust/scripts/chrome/http_diff.py
done
