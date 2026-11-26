# Wave 9 slot 5: submissions-writes

UTC 2026-11-26 15:49 to ~17:40.

## Done
| Target | Moved (this run) | Commit |
|---|---:|---|
| `POST .../assignments/:id/submissions/:id` web comment (SpeedGrader), from the w8 leftover | 3 of 24 suite POSTs in speedgrader specs now `served="rust"` | `0376eb70d3a` |

- Landed the w8 patch (also fixes the API comment path: `anonymous`,
  `cached_attachments`, attempt stamp, `submission_comments_count`).
- Each guard now has its own fallback reason. That showed the real blockers:
  `submission[id]` and `submission[attempt]` keys (now accepted, matching
  Rails' param rebuild for non-submitters and the `assignments_2_student`
  attempt rule) and `draft_comment=true` (now ported: draft row, no
  participation, no posting).

## Gates
1. `w8_diff.py` (3 new cases: draft posted, draft manual, id+attempt):
   17 of 17 identical.
2. `both-modes.sh --only "external rust"`, slot 5, the 91 check-suite ids of
   `speedgrader_comments_spec` + `grades/speedgrader/speedgrader_spec`:
   91/91 pass in both modes.
3. Same run: comment POSTs 3 `served="rust"`, 21 fallback, all
   `submissions#update web comment guard 10` (renamed in the commit to
   `... would post submission`).
4. Negative control: skipped for time.

## Left (largest first)
- Comment that auto-posts (21 here): `comment_causes_posting?` ->
  `update!(posted_at:)` -> `post_submissions`. Needs a port of
  `Assignment#post_submissions` (scores, audit, notifications). Drafts on
  unposted auto-policy submissions also stay in Rails: their `hidden` uses
  `graded_or_resubmitted_without_posting?`.
- `submissions_api#update grading` (258, `grade_student`), not started.
- `submissions#create` submit_homework API (19) / web (9).

## Security
- Authorization unchanged from the w8 patch: comment + grade + read rights
  and `manage_grades`/`read_as_admin`; outsiders and self-comments fall back
  (gate 1 covers both). No shared files changed.
