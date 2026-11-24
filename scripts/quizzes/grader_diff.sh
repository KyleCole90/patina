#!/usr/bin/env bash
# Differential check: Rails Quizzes::SubmissionGrader.score_question vs Rust
# canvas_web::routes::quizzes::grader::score_question across all 14 question types.
set -euo pipefail
cd "$(dirname "$0")/../../.."
SLOT=${SLOT:-5}
OUT=$(mktemp /tmp/quiz_grader_fixtures.XXXXXX.json)
trap 'rm -f "$OUT"' EXIT

docker compose run --rm -T \
  -e PARALLEL_INDEX=$((SLOT + 1)) \
  -e CANVAS_DATABASE_TEST="canvas_test_$SLOT" \
  -e SUPPRESS_OUTPUT=1 \
  -e DISABLE_SPRING=1 \
  web bin/rails runner rust/scripts/quizzes/grader_diff.rb \
  | awk 'found{print} /^---QUIZ_GRADER_JSON_START---$/{found=1}' >"$OUT"

(cd rust && QUIZ_GRADER_FIXTURES="$OUT" CARGO_TARGET_DIR=/scratch/cargo/quizzes \
  mise exec rust@stable -- cargo test -p canvas-web --lib routes::quizzes::grader -- --nocapture)
