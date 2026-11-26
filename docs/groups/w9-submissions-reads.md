# Wave 9: submissions-reads (slot 6)

Start about 10:15 UTC, last commit about 12:00 UTC. Base 0c31cb3f203.
Rust lines: +28 -2 (plus one gate script set). Moved 23 cp8 requests to Rust.

## Done
| Target | Moved (cp8) | Commit |
|---|---:|---|
| `submission_attempt_json discussion checkpoints` | 23 | cd6efef89d6 |

- All 23 were `GET /api/v1/courses/:id/students/submissions` (gradebook with
  `include[]=sub_assignment_submissions&grouped=1`, student assignments page).
  `render_submissions_batch` now runs `checkpoints::preload`/`finish` for parents
  with sub-assignments, the way `submissions#show` already does, and reloads rows
  with the sub-assignments and their submissions. Group-category topics still fall
  back (`submission discussion_entries`), as before.
- Same commit, same route: grouped `sis_user_id`/`integration_id` were emitted
  (as null) for pseudonyms with no SIS id. Rails' `SisPseudonym.for` defaults to
  `require_sis: true`, so they are now omitted. No value was exposed (both null).

## Gates
- Gate 1: `http_diff_checkpoints.sh` 10 of 10 (teacher grouped/ungrouped,
  section-limited TA and student on the gradebook URL refused with 403, both
  students self, outsider 403). Grouped `submissions` arrays are sorted by id:
  Rails loads them with no ORDER BY (`Submission.active.where`, controller line 526).
- Gate 2: gradebook_grade_edit:258 (4), gradebook_grade_detail:397 (18),
  assignments_student:610 (1). External 23/23. Rust 23/23 on the final HEAD build;
  an earlier rust run failed grade_detail [1:2:7:1] once (slick-row not found,
  the flake cp8 already lists) and it passed on two reruns.
- Gate 3: 23 of 23 `students/submissions` in gate 2 `served="rust"`, 0 fallbacks.

## Left (cp8 counts)
`submissions#show without ?preview` (53, the 467-line HTML view, not doable in the
timebox), rubric assessments create (26), `provisional_grades#publish` (14, write
path), `submissions#index zip download` (12), plus the wave 8 leftovers.

## Notes
Rails slot 6 must be restarted after a spec run before gate 1: it caches the
`DeveloperKey.default` the spec truncation deleted (token auth then 500s).
The shared tree didn't build (`routes/gradebook/rubrics.rs`, another worker), so
the final gate build came from a private worktree on HEAD b7123dc2d8b.
