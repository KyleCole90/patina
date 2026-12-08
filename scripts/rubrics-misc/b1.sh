#!/usr/bin/env bash
# Gate 1 for batch 1 (slot 18): b1.sh. Run from the shared checkout root.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# docker compose must run from the shared checkout, never a worktree
cd /home/kyle/dev/canvas-lms
. $here/env.sh
rails_env=$(rust/scripts/rails-test-server.sh | tail -1)
rust_env=$(rust/scripts/rust-test-server.sh | tail -1)
rails_url=${rails_env#CANVAS_EXTERNAL_SERVER=}; rust_url=${rust_env#CANVAS_EXTERNAL_SERVER=}
tmp=/scratch/wave20/rubrics-misc/tmp; mkdir -p $tmp
name=${1:-b1}
docker cp $here/${name}_setup.rb canvas-lms-web-1:/tmp/rm_${name}_setup.rb
setup=$(runner /tmp/rm_${name}_setup.rb 2>$tmp/$name-setup.err | grep '^{')
[ -n "$setup" ] || { echo "setup failed"; tail -20 $tmp/$name-setup.err; exit 2; }
docker restart "canvas-test-server-$SLOT" >/dev/null
for i in $(seq 90); do docker exec canvas-lms-web-1 curl -sf "$rails_url/health_check" >/dev/null 2>&1 && break; sleep 1; done
log_before=$(docker logs "canvas-rust-test-server-$SLOT" 2>&1 | wc -l)
docker cp $here/diff.py canvas-lms-web-1:/tmp/rm_diff.py
docker cp $here/${name}_cases.json canvas-lms-web-1:/tmp/rm_${name}_cases.json
echo "$setup" > $tmp/$name-setup.json
echo "$setup" | docker exec -i canvas-lms-web-1 python3 /tmp/rm_diff.py "$rails_url" "$rust_url" /tmp/rm_${name}_cases.json
docker logs "canvas-rust-test-server-$SLOT" 2>&1 | tail -n +"$((log_before + 1))" | sed 's/\x1b\[[0-9;]*m//g' > $tmp/$name-rust.log
echo "served_rust=$(grep -c 'served="rust"' $tmp/$name-rust.log) served_proxy=$(grep -c 'served="proxy"' $tmp/$name-rust.log)"
grep 'fallback=' $tmp/$name-rust.log | sed -n 's/.*fallback="\([^"]*\)".*/\1/p' | sort | uniq -c | sort -rn | head -20
if [ -f $here/${name}_rows.sh ]; then . $here/${name}_rows.sh; fi
