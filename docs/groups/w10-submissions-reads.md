# Wave 10: submissions-reads (slot 6)

Start 19:35 UTC, end 22:25 UTC (commit lock waited 70m). Base daf3e4fe67d.
Rust lines: +2342 -40 (plus 389 template, 327 gate scripts). Moved 57 cp9 requests.

## Done
| Target | Moved (cp9) | Commit |
|---|---:|---|
| `submissions#show`, `anonymous_submissions#show`, `submissions/downloads#show` | 57 | ffca56d97fa |

- Ported `SubmissionsController#show`, `AnonymousSubmissionsController#show`
  (53 + 4 cp9 reqs), and `?download=` (`Submissions::DownloadsController#show`,
  via `api::serve` so `<img src="...?download=...&inline=1">` non-HTML Accept
  headers are served directly as 302).
- Reused `speedgrader/page.rs` rubric rendering (`render_rubric_full_for_show`,
  `render_rubric_dialog`, `build_rubric_full_json`) and fixed YAML int/float
  formatting for `min_points` and criterion `points`.
- Security: enforces `Submission#read`, anonymous grading & anonymous peer review
  gates, `restrict_quantitative_data` (RootAccount flag + course setting),
  unposted/muted grade hiding, and `mark_read` only on student self-view.

## Gates
- Gate 1: `http_diff_show.sh` 19 of 19 identical (HTML, ENV, crumbs, title,
  body class, 302 Location, `mark_read`, and 5 refused cases: anon peer review
  on non-anon URL, teacher on anon grading, other student, outsider, download
  outsider).
- Gate 2: `both-modes.sh --only "external rust"` matched identically across
  `assignment_allowed_attempts_spec` (6/6), `assignments_anonymous_moderated_spec`
  (4/4), `assignments_submissions_teacher_spec` (7/8 both), `assignments_peer_reviews_spec`
  (30/30), `assignments_submissions_student_spec:47` (RQD 1/1), and
  `speedgrader_teacher_submission_spec:277` (inline download 1/1).
- Gate 3: 99+ `served="rust"` logged on slot 6, including 302 on inline download;
  only expected fallbacks (refused 401s, `checkpoints_parent`, `mobile_embed`,
  `plagiarism`, `restrict_quantitative_data`).
- Gate 4: skipped after the 70m commit lock exhausted the timebox.

## Left (cp9 counts)
- `rubric_assessments#create`: `learning_outcome_results` (12), `peer_review` /
  `self_assessment` (9), `use_for_grading` (5). Gate 1 draft scripts saved in
  `/scratch/wave10-leftovers/submissions-reads/`.
- `submissions/previews#show`: `originality_score` (11), `historical version`
  (5), `flash notice` (4).
- `provisional_grades#publish` (14, needs `GradeCalculator`), `submissions#index`
  zip download (12), plus serializer/speedgrader long-tail (`turnitin_data` 14,
  quiz `submission_history` 8, `discussion_entries` 8, `peer_review_submissions`
  7, `assignment overrides` 10).

## Notes
Shared tree failed to build due to other workers' uncommitted files; built from
private worktree `/scratch/wt/w10-submissions-reads` (cleaned up on exit).
