# YAML codec (wave 1, Gemini 4 Neon @medium)

`canvas_core::yaml`: decode and encode the Psych YAML that Canvas stores in
serialized columns (hashes, arrays, symbols, BigDecimal, times, the classes in
Canvas's `ADDITIONAL_ALLOWED_CLASSES`). Anything outside that subset is a typed
error, so callers hand the request to Rails instead of guessing.

## Gates (rerun by the parent)
- Ruby to Rust: 142 Psych-generated fixtures decode to equal values and
  re-encode to identical bytes; unsupported inputs return typed errors.
  `cargo test -p canvas-core` green.
- Rust to Ruby: `fixtures/check_yaml.rb` loads Rust-written YAML with
  `Psych.safe_load`: 6 cases, 0 failures. Thin; widen it when a writer needs it.
- First user: grading standards now read `data` (including points-based
  BigDecimal schemes) through the codec. `grading_config/http_diff.sh` on
  slot 5: reads 1116/1116 identical, writes 49/50. The one difference is
  `error_report_id` on a DELETE where both servers return the same 500.
- Negative control: not run by the worker.

## Cost
| | |
|---|---|
| Wall clock | 2026-11-23 ~14:40Z to 15:41Z (last commit) |
| Rust lines | ~2,600 codec, ~4,400 fixtures and tests |
| Commits | 16417aedcb2, 6dfd20a09cb, 0770cf82493 |
| Blocked | ended its turn twice to "wait" for a build and never resumed; the parent ran the last gates and wrote this report |
