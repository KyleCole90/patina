# Wave 8 slot 5: submissions-writes

UTC 2026-11-26 10:30 to ~13:10 (the last 40 min went to commit-guard queueing).

## Done
| Target | Requests moved (cp7) | Commits |
|---|---:|---|
| Unregistered `POST .../submissions/:id/read/:item` (rubric 6, comment 4) and `POST .../submissions/:id/reassign` (7), sent as jQuery `_method=PUT` | 17 | `7e1d9a00d6b` (shared), `ee32a7036e1` |

- `7e1d9a00d6b` (shared, backwards-compatible, no behavior change):
  `routes/speedgrader.rs` re-exports `submission_attrs_map`,
  `format_points_grade` and `submission_word_count` as `pub(crate)` for the
  web comment port (see Left).
- The POST routes call the PUT handlers only when `_method=put`. Any other
  POST falls back to Rails, which answers with its routing 404.

## Security
- `get_user_considering_section` (submissions.rs, used by 18 handlers) gave an
  outsider 403 where Rails gives 404. Rails' `enrollment_visibility_level_for`
  returns `:restricted` for a viewer without `read_roster` or an admin right,
  and that viewer can see only themselves and the users they observe. Rust now
  does the same. The change only narrows access. The first version broke
  observers (`returns grading information for observers`), gate 2 caught it,
  and the fix landed before the commit.

## Gates
1. `rust/scripts/submissions-writes/w8_diff.py` (+ `w8_setup.rb`): 14 of 14
   identical on the final binary. Each server gets its own seeded copy of the
   data, and the diff normalizes ids, timestamps and random
   `lti_id`/`lti_user_id`/`anonymous_id`. It covers read/rubric, read/comment,
   an outsider (404, both PUT and POST), reassign by a teacher, with no due
   date, and by a student (403), and POST without `_method` (404).
2. `both-modes.sh --only "external rust"`, slot 5, check-suite ids: 45
   selenium examples (moderated_marking, rubrics_teacher, speedgrader_*,
   student grades pages) pass in both modes. `submissions_api_spec`: 403/403
   external; rust mode was 403/403 after the observer fix.
3. Rust-only rerun of the selenium ids: 17 `served="rust"` POSTs on these
   routes, and the only fallbacks are the 29 web comment POSTs (see Left).
4. Negative control: skipped for time.

## Left (largest first)
- `submissions_api#update grading/complex write` (257). It needs
  `grade_student`; see the w7 report.
- `POST /courses/:id/assignments/:id/submissions/:id` (30, SpeedGrader
  comments). The port is written and passes gates 1 and 2, but all 29 suite
  requests still fell back under a single shared reason. It is uncommitted, in
  `/scratch/wave8-leftovers/submissions-writes/` with a README of next steps.
  The patch also fixes the existing API comment fast path, which leaves
  `submission_comments_count`, `cached_attachments` and `anonymous` different
  from Rails.
- `submissions#create` submit_homework API (19) and web (9).
