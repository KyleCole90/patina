# Fixer cp11-fixB: `submission discussion_entries`

Fallback at checkpoint 11: 117 proxied requests (64 GET show, 44 PUT update, 8 GET students/submissions).

Cause: the serializer reads `discussion_entries` from `CheckpointRows.entries`, keyed by
submission id. That map held only parent submissions, but checkpoint sub-assignments reach the
same topic through `parent_assignment`, and `sub_assignment_submission_json` runs
`submission_json` on each one. students/submissions also preloaded entries only for checkpoint
parents, not for plain graded discussions.

Fix (`routes/submissions/checkpoints.rs`, `reads.rs`): give each sub-submission the parent's
entries (Rails computes them and then slices them away), and preload for every
`discussion_topic` assignment in students/submissions.

Still a fallback: group topics (child-topic search; update refuses them earlier), and entry
HTML beyond plain `<p>text</p>` (the shared `api_user_content` limit).

Gates (slot 2):
1. `scripts/submissions-reads/discussion_entries_diff.sh`: 13 of 14 identical. Refused cases
   match (another student: 403, outsider: 404). The only diff is a PUT `preview_url`
   version=2 vs 3. Each regrade adds a version and Rails reports one fewer; reproduced
   alternating Rails/Rust (1, 3, 4, 6, 7), so it comes from update, not this change.
2. External vs Rust: grade_detail 84/0 vs 84/4, discussion_submissions 40/0 both,
   srgb_grading 30/0 both, graded_discussion_nav 6/0 both, excuse_assignment 18/0 both.
   The 4 grade_detail failures (1:2:1:6, 1:1:3:1:4, 1:1:1:3, 1:1:1:5) also fail on the HEAD
   binary, which had 22 failures; the checkpoint examples now pass.
3. Gate 2 Rust log: 0 `submission discussion_entries` fallbacks, 909 submissions served by Rust.
4. Negative control (drop the parent's last entry): gate 1 goes to 2 of 14 (only the 403/404).

Cost: 2026-11-27 12:58 to 14:15 UTC; +14/-4 Rust lines; no shared-layer changes.
