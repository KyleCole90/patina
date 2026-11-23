#!/usr/bin/env bash
# Runs Gates 1, 2, and 3 for crates/jobs/src/ruby.rs on slot SLOT (default 5):
# builds the static musl Rust enqueue helper binary and executes diff.rb in a
# one-off web container with a real Delayed::Worker.
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:-5}
target=x86_64-unknown-linux-musl
worktree=${WORKTREE:-$PWD}

mkdir -p rust/target/jobs-ruby
(
  cd "$worktree/rust"
  CARGO_TARGET_DIR=/scratch/cargo/jobs_ruby \
    CC_x86_64_unknown_linux_musl=gcc LIBZ_SYS_STATIC=1 \
    mise exec rust@stable -- cargo build --quiet --target "$target" -p canvas-jobs --example ruby_enqueue_fixture
)
cp "/scratch/cargo/jobs_ruby/$target/debug/examples/ruby_enqueue_fixture" rust/target/jobs-ruby/ruby_enqueue_fixture
chmod +x rust/target/jobs-ruby/ruby_enqueue_fixture

pg_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' canvas-lms-postgres-1)
db="canvas_test_$slot"

docker compose run --rm --no-deps -T \
  -e RAILS_ENV=test \
  -e DISABLE_SPRING=1 \
  -e PARALLEL_INDEX=$((slot + 1)) \
  -e CANVAS_DATABASE_TEST="$db" \
  -e RUST_ENQUEUE_BIN=/usr/src/app/rust/target/jobs-ruby/ruby_enqueue_fixture \
  -e FIXTURE_PATH=/usr/src/app/rust/target/jobs-ruby/fixture.json \
  -e RUST_DATABASE_URL="postgres://postgres:postgres@${pg_ip}:5432/${db}" \
  web bin/rails runner rust/scripts/jobs_ruby/diff.rb
