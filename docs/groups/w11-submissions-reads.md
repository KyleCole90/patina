# Wave 11: submissions-reads (slot 6)

Start 08:53 UTC, end 11:18 UTC. Base `25e3c0eef70`.
Ruby covered (`route-groups.md`): submissions 9050 (5933), speedgrader 2273 (1668), gradebook 5848 (4137).
Rust added: +3122 -189 total across 5 commits (~+2215 -189 Rust/template, +907 gate scripts). Moved 82 cp10 requests.

## Done
| Target | Moved (cp10) | Commit |
|---|---:|---|
| `rubric_assessments#create` (LO, peer/self, use_for_grading) | 26 | `256e2ed932a` |
| `submissions/previews#show` (originality_score, versions) | 16 | `939972bc88d` |
| `provisional_grades#publish` (score recompute, comments, rubrics) | 14 | `078fe36a605` |
| `gradebooks#grade_summary` (anonymous comment author) | 14 | `3813cce56b2` |
| `submissions#index` zip download (`?zip=1`, ContentZipper) | 12 | `fa517837269` |

## Gates
- Gate 1: `http_diff_ra` 12/12, `http_diff_previews_ext` 6/6, `http_diff_publish` 9/9, `http_diff_gs_anon` 3/3, `http_diff_zip` 5/5 identical (HTTP + DB side effects; all `served="rust"`). `cargo test -p canvas-web --lib table_tests` passed.
- Gate 2: `grades_spec` 12/12, `speedgrader_rubric_spec` 7/7, `speedgrader_moderated_grading_spec` 9/9, `peer_review_rubrics_spec` 11/11, `speedgrader_rubrics_spec` 21/22, `provisional_grades_api_spec` 60/60 check-suite (2 non-check-suite stub/mock failures), `speedgrader_anonymous_moderated_marking_spec` 11/11, `moderate_submissions_with_graded_rubrics_spec` 1/1, `da_assignments_spec` 21/21, `speedgrader_teacher_submission_spec` 21/22, `gradebook_spec:296` + `gradebook_a11y_spec:443` + `assignments_spec:264` all pass. 2 unrelated debug failures hit pre-existing `Account` `manage_admin_users` `debug_assert!` in `crates/policy/src/lib.rs:93`.
- Gate 3: `rubric_assessments#create` 0 fallbacks; `grade_summary` 0 fallbacks; `provisional_grades#publish` 27 `served="rust"` (1 `rubric outcome tracking`); `previews#show` 36 `served="rust"` (0 target fallbacks, 1 `unauthorized`); `submissions#index?zip=1` 12 `served="rust"` (0 fallbacks).
- Gate 4: broke `moderation.rs` publish score (`pg.score` -> `Some(999.0)`); `http_diff_publish` dropped to 1/9 and `provisional_grades_api_spec.rb:360` failed (1/1); reverted.

## Shared-Layer, Leftovers & Blockers
- Shared-layer changes committed: none (`page/` `flash_notice` 5-line diff held due to concurrent `page/layout.rs` edits, archived in `/scratch/wave11-leftovers/submissions-reads/target2-flash-notice.patch`).
- Leftovers in `/scratch/wave11-leftovers/submissions-reads/`: `target2-flash-notice.patch` (4 cp10, passed Gate 1/2), `target6-serializers-and-debug-panic.patch` + `http_diff_t6.*` (19 cp10: `peer_review_submissions`, `speed_grader.json turnitin_data`, `quiz_submission_version`, plus `manage_admin_users` debug fix).
- Remaining cp10 tail: `submissions/previews#show flash notice` (4), `submission turnitin_data` (8), `submission_json peer_review_submissions` (7), `speed_grader.json turnitin_data` (6), `quiz_submission_version` (6), quiz `submission_history` (8), `discussion_entries` (8), `submissions#show checkpoints_parent` (6).
- Blockers: `/scratch/wt/commit.lock` contention (resolved by batched `commit-paths.sh`), Postgres crash recovery at 10:25 UTC (~3.5m), pre-existing `manage_admin_users` `debug_assert!` in debug builds.
