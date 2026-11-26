# Wave 7 slot 5: submissions-writes

Timebox about 2 h (UTC 2026-11-25 ~19:40 to ~21:45). One target done.

## Done
| Target | Requests moved (cp6) | Commits |
|---|---:|---|
| `final grade override` (`GET /api/v1/courses/:id/users`, `/api/v1/courses.json` with `total_scores`) | 22 | `f48fca3b73d` (serializers, shared), `24c81449db1` (courses callers + gate scripts) |

- Shared change (own commit, backwards-compatible): `canvas_serializers::Rows`
  gains `final_grades_override: HashMap<course, bool>`. Empty by default, so
  every other caller still falls back exactly as before. `course.rs#total_scores`
  now applies `allow_final_grade_override?` (admin: `override_grade`/`override_score`;
  others: `effective_*` scores), and `grades_hash` reads the map when the caller
  passes no flag.
- `routes/courses.rs` gets `load_final_grades_override` (same flag resolution as
  `enrollments/api.rs`), called from `users_action` and both `show_index` loads.

## Gates
1. HTTP parity, `rust/scripts/submissions-writes/fgo_diff.py`: 11 of 11
   identical (flag on, flag off, no grading standard; teacher, student, and a
   refused outsider, 403). It sends one warm-up request to Rails per case,
   because Rails stamps `enrollments.last_activity_at` on the first request.
2. `both-modes.sh --only "external rust"`, check-suite ids, slot 5:
   `courses_api_spec` 427/427 both modes; `grade_override_spec` 12/12 both modes.
3. During gate 2: 0 `final grade override` fallbacks. 565 rust, 126 fallbacks,
   all in other areas (`course update complex field` 22,
   `courses#create callbacks` 16, `current_grading_period_scores` 14).
4. Negative control: skipped for time.

## Left (largest first)
- `submissions_api#update grading/complex write` (258), `update_anonymous` (3):
  needs `Assignment#grade_student` (grade parsing per grading type, versions YAML,
  grade-change audit rows, post policies, late/missing policy, GradeCalculator
  recompute, notifications). Nothing in Rust ports it yet (`rubric_assessments`
  and `provisional_grades#publish` also hand it to Rails). It is the shared
  blocker for about 280 requests and is too big for a 2 h slot. Recommend
  one worker for a `grade_student` module in `crates/db`, built on
  `grade_calculator::recompute_final_score`.
- `submissions#create` submit_homework API (19) and web (9): `submit_homework`.
- Unregistered `POST /courses/:id/assignments/:id/submissions/:id` (30): it is
  `_method=PUT` for `submissions#update` web, which still falls back as
  `comment/submission write`. Registering POST alone would not cut proxied requests.
- `.../submissions/:id/reassign` (7); POST `read/rubric` (6) and
  `read/comment` (4), which are PUT routes reached through `_method`.

## Notes
- Security: no authorization change. The users route keeps its checks (an
  outsider still gets 403), and the override shows only through existing
  `manage_grades`/`view_all_grades` and `grade_permissions` gates.
- Commit incidents (my fault, repaired):
  - I committed through a private `GIT_INDEX_FILE` read before the
    multi-minute guard. `24c81449db1` landed with a tree older than its parent
    and reverted `d85b87bbae1` (pages CR assignment_json). The coordinator
    restored it, and so did my `3e68fd583ae`.
  - `3e68fd583ae` hit the same race and reverted `ef6db7513e8` (layout
    dashboard flags and scripts). The layout worker restored them in
    `a5dda157736`, and HEAD now matches `ef6db7513e8` for those files.
  - `f52957960af` carries my courses message but holds submissions-reads
    serializer code (assignment.rs, submission.rs, submissions_ext.rs). It
    reverts nothing. Only its message is wrong.
  - Lesson: build the tree on the exact parent, guard that tree, then CAS the
    ref, or use `rust/scripts/commit-paths.sh`.
- Also slowed by: another worker's uncommitted edits in the same serializer
  files. The commit guard fails from a linked worktree because git exports
  that worktree's `GIT_DIR` to the hook. Gate 1 seeding needed a
  `DeveloperKey.default` account binding on a fresh DB.
- Rust lines added: about 72 in the crates, plus about 90 in the gate scripts.
