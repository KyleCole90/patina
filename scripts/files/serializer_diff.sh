#!/usr/bin/env bash
# Byte-for-byte differential gate for attachment_json and folder_json against Rails.
# Reuses canvas_policy_files seeded by policy_diff.sh (or seeds it if --seed is passed).
set -euo pipefail
cd "$(dirname "$0")/../../.."
pg=canvas-lms-postgres-1
web=${CANVAS_WEB_CONTAINER:-canvas-lms-web-1}
db=canvas_policy_files
out=rust/target/files_serializers.jsonl
mkdir -p "$(dirname "$out")"

if [[ "${1:-}" == "--seed" ]]; then
  rust/scripts/files/policy_diff.sh >/dev/null
fi

docker exec -e RAILS_ENV=test -e DISABLE_SPRING=1 -e CANVAS_DATABASE_TEST=$db \
  -e OUT="/usr/src/app/$out" \
  "$web" bash -c "cd /usr/src/app && bin/rails runner rust/scripts/files/record_serializers.rb" 2>&1 |
  grep -v -e 'DEPRECATION WARNING' -e 'level=warning'

ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$pg")
password=$(docker exec "$pg" printenv POSTGRES_PASSWORD)
export CANVAS_FILES_SERIALIZERS_DATABASE_URL="postgres://postgres:$password@$ip:5432/$db"
export CANVAS_FILES_SERIALIZERS_CASES="$PWD/$out"
cd rust
CARGO_TARGET_DIR=/scratch/cargo/files mise exec rust@stable -- \
  cargo test -p canvas-serializers --test differential_attachment -- --nocapture --test-threads=1
