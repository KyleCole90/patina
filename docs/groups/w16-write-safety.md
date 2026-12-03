# w16 write-safety

Slot 6. 2026-12-03 02:38 to 08:52 UTC. Log: /scratch/wave16-leftovers/write-safety/LOG.md.

## What changed
- `ef0c8efd165` shared: `Fallback::AFTER_WRITE` / `Fallback::after_write(e)`.
  `proxy::forward_parts` answers it with Rails' 500 (the API JSON or "Internal
  Server Error") and never forwards it, so Rails never redoes the writes.
- `5eeecf712ba` `rust/scripts/write-safety/check.py`. It works per function
  and tracks braces. It flags a `Fallback` reachable after a write in the same
  function. A transaction arms the check at `commit()`. Deliberate cases carry
  `// write-safety: why` or `// write-safety-reset: why`. Runs: 960 flags to 0.
- `37904b57c8e` (142 files) job 1:
  - The 31 `Fallback("enqueue …")` sites and the other job, progress, transaction
    and database errors after a write now return `after_write`.
  - Checks moved before the first write: file preflight, k5 reparent, brand
    config flash, course event JSON, eportfolio and zip export, registration,
    quiz all_day, notification preferences, rubric association, profile
    `persist_inferred`, and `post_submissions_guard` for unmute.
  - In grade saves, a `GradeError::Fallback` after an earlier entry saved now
    returns 500.
  - 71 deliberate cases are annotated.
- `345513588cd` jobs 2 and 3:
  - `DiscussionEntry :reply` needs the topic to be `threaded?`: the discussion
    type, threaded replies in the topic or its child topics, or checkpoints
    plus the flag. This holds for every caller, and the web entry JSON's local
    fix is gone.
  - Entry create stream items now write Rails' reloaded `TimeWithZone` times,
    nil as `key: `, the topic's `updated_at` from before the write, and
    `User#short_name` falling back to the user's name.
- `8c7e37223e9` gate scripts:
  - New case sets `ws_entries`, `ws_locks` and `ws_change_password`, with seed
    fixtures.
  - `FORCE_SQL` runs SQL after the snapshot, used to force an error.
  - `lti_id` is masked inside stream-item YAML.
- `6d079638e36` job 4 (its message says change_password "was not ported"; it
  means the route was proxied):
  - `courses#locks` answers quiz and topic `locked_for?` itself. A quiz with
    overrides or module items still falls back; this is a GET and nothing has
    been written yet.
  - `pseudonyms#change_password` is ported: password, channel confirm, notification
    policies, `user.register`, the 400 refusals, and `reset_session`.
- `4be4ba70672` job 4: `accounts/:id/files`. Rails reads `Account::TAB_FILES`, which doesn't exist,
  so an authorized user gets its 500 page and error report. Everyone else gets
  the files 401 page or the login redirect.

## Gates
- Gate 1:
  - entry_create 16/16 (8/16 before; only stream_items differed).
  - ws_entries (API add_entry/add_reply, side_comment topic) 20/20.
  - ws_locks 20/20, with lock bodies identical.
  - ws_change_password 15/15.
  - ws_files_pages 10/10.
  - Forced enqueue error (a trigger on `delayed_jobs`): Rust answers 500 itself
    and nothing is proxied. The body matches except Rails' `error_report_id`.
- Gate 2 (rust vs external, check-suite ids), all OK: discussion_topics_api 245,
  courses_api 427, accounts_api 194, submissions_api 403, users_api 274,
  groups_api 117, files_controller_api 144, rubrics_api 66, content_exports_api,
  enrollments_api 221.
  - The one failure, submissions_api [1:82:1:7:6:1:1], fails on Rails only.
  - No check-suite spec hits `/courses/:id/locks`,
    `pseudonyms#change_password` or `/accounts/:id/files`, so gate 1 is their
    only gate.
- Gate 4: a build in its own target dir with entry create switched back to
  plain times. entry_create falls to 8/16 on stream_items.

## Left, and why
- `files#index` for a user with groups (`get_all_pertinent_contexts` group order) still falls back.
  It is a GET with no writes; there was no time left after the four ports above.
- A 500 after a write leaves the rows written before the error. Rails rolls back
  its transaction, and Rust writes across several statements. No `ErrorReport`
  row is written and no `error_report_id` is returned.
- The checker does not follow callees, and textual order stands in for
  control flow. A fallback inside a callee after its own writes is not
  flagged (for example `update_submission` after `save_provisional`).
- The policy differential test (`policy/tests/differential.rs`) needs `world.sh`,
  and it records no DiscussionEntry answers.
