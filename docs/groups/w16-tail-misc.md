# w16 tail-misc

Slot 6, worktree from `3a30ea8dc64`. Log: `/scratch/wave16-leftovers/tail-misc/LOG.md`.

## Already fixed at HEAD (skipped)
cp16-tail had already ported each of these, and each commit is in HEAD:
`accept_update` ToolProxyService `48671372fee`, POST rubric_associations 404 `4d1bccb9aec`,
graphql `UpdateDiscussionTopic` unpublished `a8b997573b9`, unregistered POST `inline_view` `eee1512cca3`.

## What changed
- `13d24e04558` (shared, additive): `submission_callbacks::sends_to_stream`, the condition
  `on_update_send_to_streams` uses.
- `81a20ae83fb` quiz YAML order: Rails dumps an in-memory record's attributes in the order they were
  first read or assigned. These orders were captured from Rails' own rows:
  - Quiz completion: the Submission version and stream item put 17 keys first (`assignment_id`, `score`, ...).
  - Fudge/score update: `mark_unread` loads the submission and `with_versioning(explicit: true)` saves it, so
    `workflow_state` and `grade` come first. That explicit save sends the stream item with the old score.
    The grade save skips it (`@already_sent_to_stream`). Rust used to send a second, fresh item.
  - The QuizSubmission's own version: `grade_submission`'s order, with times as `TimeWithZone`s sharing one
    zone (`&1`/`*1`). `update_scores` re-encodes with the same anchors.
- `63299796933` modules: content tag destroy and module destroy run the pace publish (`after_save`, inside
  `save!`) before they enqueue the SLM recompute and `update_downstreams`. Outside test mode, the pace
  jobs now get lower `delayed_jobs` ids, as they do in Rails. Test-mode rows are unchanged. The test-mode
  downstream prerequisite parse stays inside the first transaction (write-safety).
- `ffc2ae541f8` scripts: `scripts/tail-misc/{servers.sh,gate2.sh,quiz_yaml_diff.py}`.

## Gates (release builds)
| Gate | Result |
|---|---|
| 1 quiz | `quiz_yaml_diff.py` after `module-progression/common.sh mp2`: version YAML byte-identical except ids, times, tokens, uuids and anonymous ids. Before: 0/6. After: 6/6. mp2 overall: 10/14 both before and after. The gate's DB diff shows one table per case. Before, it showed `stream_items.data`; after, `versions.yaml` only for the fixture's random `quiz_data` answer ids and `assessment_question_id`. |
| 1 paces | `modules-a/run.sh paces`: 21/34, the same as modules-a's result, with the same pre-existing diffs (web XHR cache-control, course and assignment_group touches, rename version, reorder key order). Pace tables are identical in every case. The production order can't run on test-mode servers, which run the SLM inline. |
| 2 | `gate2.sh`, 10 files, 374 examples, 0 failures in external and rust modes (context_modules_api 98, context_module_items_api 121, context_modules 49, blueprint_modules 5, quiz_submissions_api 46, outstanding_quiz_submissions 6, quizzes_student 16, quizzes_grading_teacher 6, speedgrader_quiz_submissions 6, context_modules_progressions 21). |
| 3 | Rust server log for the gate 2 run: 1,252 `served="rust"`, 0 proxied. |
| 4 | Own target dir `/scratch/cargo/tail-misc-neg`, with the completion order removed: the mp2 completion cases show a `stream_items.data` diff again. |

`Fallback(` counts in the touched files: 120 before and 120 after. None of these items was a fallback.
write-safety `check.py`: 147 before and 147 after.

## Left, and why
- Grades page course order (w16-page-parity2): not a Rust gap. `users#grades` runs Rails' SQL as is, with
  no ORDER BY (`user_current_enrollments_for_grades`), so both servers read heap order. `page-tools/pages_diff.py`
  already sorts that table, because two Rails runs disagree with each other.
- mp2's quiz fudge uses only the non-reload `update_scores` path. The older-attempt path still falls back.
- Gate 2's specs truncate the slot DB. Run gate 1 after reseeding:
  `TRUNCATE accounts CASCADE`, raise the sequences, then `Account.default(force_create: true)`.
