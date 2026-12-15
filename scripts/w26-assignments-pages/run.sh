#!/usr/bin/env bash
set -euo pipefail
script_dir="$(cd "$(dirname "$0")" && pwd)"
cd /home/kyle/dev/canvas-lms
SLOT=${SLOT:-2}
slot_env="-e PARALLEL_INDEX=$((SLOT + 1)) -e CANVAS_DATABASE_TEST=canvas_test_$SLOT"
export CANVAS_TEST_SERVER_NAME="canvas-test-server-$SLOT"
export CANVAS_TEST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true -v $PWD/rust/config/file_store.yml:/usr/src/app/config/file_store.yml:ro -v /usr/src/app/log"
export CANVAS_RUST_SERVER_NAME="canvas-rust-test-server-$SLOT"
export CANVAS_RUST_UPSTREAM="http://canvas-test-server-$SLOT:3000"
export CANVAS_RUST_SERVER_ARGS="$slot_env -e USE_OPTIMIZED_JS=true"
: "${CANVAS_RUST_BIN:?set CANVAS_RUST_BIN}"
rust/scripts/rails-test-server.sh >/dev/null
rust/scripts/rust-test-server.sh >/dev/null
ip() { docker inspect -f '{{(index .NetworkSettings.Networks "canvas-lms_default").IPAddress}}' "$1"; }
driver="$PWD/rust/scripts/timeparse/diff.py"
case "$1" in
  pages|access) extra="; cat $script_dir/seed.rb" ;;
  checkpoints) extra="; cat $script_dir/checkpoints.rb" ;;
  quizzes) extra="; cat $script_dir/quizzes.rb" ;;
  topics) extra="; cat $script_dir/topics.rb" ;;
  quizdates) extra="; cat $script_dir/quizdates.rb" ;;
  wiki) extra="; cat $script_dir/wiki.rb" ;;
  copy) extra="; cat $script_dir/copy.rb" ;;
  versions) extra="; cat $script_dir/versions.rb" ;;
  peer)
    extra="; cat $script_dir/peer.rb"
    # AssessmentRequest generates a 40-character slug per request.
    # Its stream item carries the same slug in the serialized record.
    # A new submission also stores its random anonymous_id in version 1.
    driver=$(mktemp)
    trap 'rm -f "$driver"' EXIT
    sed '/^        out.append(line)/i\        if table in ("public.assessment_requests", "public.stream_items"):\n            line = re.sub(r"(?<![A-Za-z0-9])[A-Za-z0-9]{40}(?![A-Za-z0-9])", "SLUG", line)\n        if table and table.startswith("public.versions") and "\\tSubmission\\t" in line:\n            line = re.sub(r"anonymous_id: [A-Za-z0-9]{5}\\b", "anonymous_id: ANON", line)' \
      rust/scripts/timeparse/diff.py > "$driver"
    export PYTHONPATH="$PWD/rust/scripts"
    ;;
  settings)
    extra="; sed '/^puts out.to_json/d' $script_dir/seed.rb; cat $script_dir/similarity.rb"
    # Rails includes the address of the anonymous view class in its
    # syllabus template exception. Keep the exception and its metadata.
    driver=$(mktemp)
    trap 'rm -f "$driver"' EXIT
    sed '/^            cols = line.split/i\            line = re.sub(r"#<Class:0x[0-9a-f]+>", "#<Class:ADDR>", line)' \
      rust/scripts/timeparse/diff.py > "$driver"
    export PYTHONPATH="$PWD/rust/scripts"
    ;;
  retry)
    extra="; cat $script_dir/clone.rb"
    fake=w26-assign-clone-$SLOT
    driver=$(mktemp)
    docker network create --subnet "198.18.$((200 + SLOT)).0/24" "$fake" >/dev/null
    cleanup() {
      rm -f "$driver"
      for server in "$CANVAS_TEST_SERVER_NAME" "$CANVAS_RUST_SERVER_NAME"; do
        docker network disconnect "$fake" "$server" 2>/dev/null || true
      done
      docker logs "$fake" >&2 || true
      docker rm -f "$fake" >/dev/null || true
      docker network rm "$fake" >/dev/null
    }
    trap cleanup EXIT
    docker run --rm -d --name "$fake" --network "$fake" --network-alias clone.fake.test \
      -v "$script_dir/clone_fake.py:/fake.py:ro" python:3-alpine python3 -u /fake.py >/dev/null
    for server in "$CANVAS_TEST_SERVER_NAME" "$CANVAS_RUST_SERVER_NAME"; do docker network connect "$fake" "$server"; done
    # The stock driver joins the addresses of both networks after a restart.
    sed 's@{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}@{{(index .NetworkSettings.Networks `canvas-lms_default`).IPAddress}}@' \
      rust/scripts/timeparse/diff.py > "$driver"
    export PYTHONPATH="$PWD/rust/scripts"
    ;;
  *) exit 2 ;;
esac
seed="(sed '/^puts out.to_json/d' $script_dir/../w25-assignments/seed.rb$extra) | docker exec -i -e DISABLE_SPRING=1 $CANVAS_TEST_SERVER_NAME bundle exec rails runner - 2>'${SEED_LOG:-/dev/null}'"
CASES_DIR="$script_dir" python3 -B "$driver" "$1" "http://$(ip "$CANVAS_TEST_SERVER_NAME"):3000" "http://$(ip "$CANVAS_RUST_SERVER_NAME"):3000" "$seed" "canvas_test_$SLOT" "$CANVAS_TEST_SERVER_NAME"
