# w16 module-progression2

Slot 10. Leftovers from w16-module-progression, all through the
`canvas_db::module_events` collector. Log:
/scratch/wave16-leftovers/module-progression2/LOG.md.

## What changed
- `0bbca9a4fd6` shared: `module_action::ActionEnv` (app, clock, domain root
  account) and `ModPerm::load_env`, so a caller with no `Ctx` can run module
  events. `with_module_actions(ctx, f)` keeps its signature.
- `056cc743227` AGS scores run `submit_homework` and `grade_student` under the
  collector. The "grade_student module completion" fallback no longer fires there.
- `440c78eea8e` quizzes: completion and score updates run the assignment
  submission's `multiple_module_actions` inline, before the quiz's own action.
  Three small fixes ride along: the auditor `request_id` is the request's, an
  API completion snapshot is a plain Hash, and the score update 403 body puts
  `status` first.
- `359fd4f3384` entries:
  - The "graded module tag" fallback is gone (the topic's assignment has its
    own module item). The first entry's submit and `:contributed` cover it.
  - The materialized-view job is `handle_asynchronously`'s:
    `synchronous: true`, the WAL position, and sender `Other`.
  - The stream item keeps the topic's `last_reply_at` from before
    `update_topic`'s `update_all`.
  - `ensure_submission` sets `attachment_ids` to `""`, on the REST and GraphQL paths.
- `eeac5107db5` the three comment paths that post a submission run
  `recalculate_module_progressions`.
- Gate scripts: `module-progression/{ags,mp2}_{setup.rb,diff.py}`, plus masks in
  `grade_diff_common.py` for per-server values (LSN, base-36 `anonymous_id`,
  `time_spent`, new comment ids, the quiz body clock, `validation_token`,
  `quiz_data` answer ids).

## Gates (final: HEAD 6633ca8 plus these changes)
| Gate | Result |
|---|---|
| 1 | `grade` 15/15 (13 before), `ags` 8/8 (5 proxied before), `mp2` 9/14. All 37 cases were served by Rust. Every case includes logged-out, stranger and student-refused requests. fuc-tail3 `entry_create` 16/16, `ws_entries` 20/20. |
| 2 | 0 failures in both modes: quiz_submissions_api 46, outstanding_quiz_submissions 6, quizzes_student 16, speedgrader_quiz_submissions 6, discussion_topics_api 245, submissions_api 403, submission_comments_api 23, context_modules_progressions 21, discussions_reply_attachment 9, context_modules_student 93. No check-suite spec sends AGS scores, so gate 1 is its only gate. |
| 3 | Rust server log after gate 2: 2,473 requests served by Rust, 0 proxied. |
| 4 | Own target dir, `run_events` dropping every `Action`: grade 7/15, mp2 7/14, ags 3/8, all failing on `context_module_progressions`. |

The 5 `mp2` diffs also show with the HEAD binary, so this change didn't cause them.
`context_module_progressions` is identical in every case. The diffs are:
- The quiz-graded submission's YAML (stream item, versions) is in column
  order; Rails uses its dirty attribute order.
- A teacher comment that posts a submission: Rails regenerates the stream item
  and writes `course_score_statistics`; Rust does neither.

## Left, and why
- Item 6 (other module fallbacks): cp16's `fallbacks.txt` has 8 proxied
  requests, none of them module ones. No check-suite request reaches the module
  edit, module HTML or GraphQL module fallbacks, so there is no traffic to
  measure or gate.
- The quiz submission YAML order and the comment-post stream item and
  statistics above. They are outside module progression.
- GraphQL's own materialized-view jobs (`ops_wave7`, `ops_wave10`) still enqueue
  the `xlog_location: nil` form. No gate covers them.
