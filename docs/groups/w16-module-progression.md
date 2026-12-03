# w16 module-progression

Rails runs module progression and conditional release inline, outside
production (`delay_if_production`), whenever a submission is graded or
submitted. Rust now does the same, in one shared place, and stops falling
back for it on the grading and submit paths.

## Changed

- 8671c18aca4 shared code.
  - `canvas_db::module_events` is a task-local collector. Grading pushes
    `Action` events (from `update_final_score`'s `multiple_module_actions` and
    `submit_homework`'s `context_module_action`), `Recalculate` events (from
    `post_submissions`) and `ConditionalRelease` events (for a graded, posted
    trigger assignment).
  - `web::routes::modules::module_action` runs these events:
    `update_for`/`update_requirement_met!`, `evaluate!`,
    `recalculate_module_progressions` plus `evaluate_all_progressions`, and
    the conditional release Progress and handler job.
  - The module and conditional release guards in `check_write_guards` fire
    only when no collector is installed. The conditional release guard also
    fires when `conditional_release_tuning` is set.
  - It also fixes two things that were wrong before this change:
    - The stream item read state is now set on grade/excuse, matching Rails.
    - The "submit" asset_user_access row is now written on submit.
- ba36dc5604c covers `submissions_api#update` (grade and status),
  `submissions#create` and gradebook `update_submission(s)`, plus the gate
  scripts in `rust/scripts/module-progression/`.
- 7b8e90a242a covers speedgrader rubric assessment grades, peer review
  submits (REST and GraphQL), and a graded discussion's first entry (REST and
  GraphQL `submit_first_discussion_entry`).
  - Entries on a topic with at most one module item now run
    `context_module_action(:contributed)` instead of falling back with
    "add_entry module tag".

## Gates

| Gate | Result |
|---|---|
| 1. HTTP and full row diff, both servers | `common.sh grade`: 13/15 identical. `common.sh cr`: 8/8 identical. Cases include logged out, stranger and student-forbidden. All 15 grade cases were served by Rust. |
| 2. Both modes, before 7b8e90a242a | 708/708 in both modes across 11 files: submissions_api, context_modules_progressions, conditional_release, course_modules2_student, assignments_submissions_student, excuse_assignment, module_selective_release_student, assignments_rubrics, modules_spec, context_modules_student, discussion_topic_show. |
| 2. Both modes, for 7b8e90a242a | Same counts in external and rust mode for discussion_topics_api (248), assignments_rubrics (33), speedgrader_rubric (7) and assignments_peer_reviews (30). |
| 3. Served counts | 1,570 logged requests, 0 proxied; 276 on touched routes. |
| 4. Negative control | Built in its own target dir, with `update_for` never saving. Grade: 5/12. CR: 4/8. The failing cases differ in `context_module_progressions`. |

Diff rows: `context_module_progressions`, `content_tags`, conditional release
rows, `progresses`, `stream_items`/instances, `delayed_jobs`,
`asset_user_accesses`, `submissions` and `discussion_*`.

Two gate 1 details:

- The two remaining gate 1 diffs are both graded discussion entries:
  - the materialized-view job's kwargs and `sender_is_object`;
  - the stream item's `last_reply_at`.

  The no-module control topic has the same diff, so it was already in the
  entry path before this change.
- In discussion_topic_show, four AI summary and nutrition facts examples fail
  in both modes, so they are not caused by this change. Line 108 (group name
  truncation) fails on and off in both modes and on both binaries.

## Left, and why

- The two graded discussion entry diffs above, from the entry path:
  - Rails' materialized-view job has `synchronous: true` and an xlog
    location; Rust's doesn't.
  - Rails' stream item has `last_reply_at: nil`; Rust's has a time.
- The "graded module tag" fallback in `entry_create` still fires when the
  topic's assignment has its own module item. It is unblocked but has no gate
  case yet.
- LTI AGS score writes keep the module guard: the `ServiceCall` there has no
  `Ctx` to run the events.
- Quizzes don't run the assignment's `multiple_module_actions` yet.
- `post_submissions` callers that install no collector skip the recalculate
  step. That was already true before this change.
- Other module fallbacks (html views, GraphQL reads, module edits) are
  untouched.
