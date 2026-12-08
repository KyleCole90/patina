# w19 notify-c: broadcast notifications (slot 13)

## Landed
- 5c96641d214 core: double-quoted YAML folds as libyaml does (first space
  past width 80, `\` before a kept space). Psych-made fixture test.
- 361b3be3770 notify_store: `plan_with`/`PlanOpts` plan daily/weekly
  summaries (DelayedMessage, `set_send_at`) and dashboard stream items
  (feed types); `write_full`. A new non-immediate default policy burns one
  id, as Rails' rescued second `create!` does.
- 08347f998d9 assignment broadcasts in Rust: Created, Changed, Due Date
  Changed on a plain REST create/update (messages, summaries, stream
  items, per-recipient zone). rust/scripts/notify-c is the gate 1 diff.
- 1e3b044a580 assignment broadcasts use time-c's shared `Zones`.
- 3cd6e60bf44 GraphQL CreateDiscussionEntry/CreateDiscussionTopic plan
  with plan_entry/plan_new_topic; the entry's materialized view job uses
  the shared enqueue; new topic view arrays stay NULL; fresh stream item
  times in UTC too; REST publish stamps last_reply_at.

## Gates
- Gate 1 (rust/scripts/notify-c/run.sh, full public-schema row diff):
  asg 16/16; disc 14/17. The 3 left are REST topic update stream item
  YAML: Rails lists attributes in first-write order and as TimeWithZone.
- Gate 2: 60 check-suite files (1,518 examples) both modes, then the 32
  discussion/announcement files again after rebase. Rust-only failures
  were calendar2_agenda:146/250 and discussions_edit_page:1218; each
  passed twice in both modes on rerun. calendar2_month (1) and
  discussion_topic_show (1) fail with Rails alone.
- Gate 4: Changed wording mutant caught (asg 15/16). write-safety: 0.
- `Fallback(` in my files: 6,903 -> 6,908 (blanket refusals became
  narrow ones). None of these reasons is hit in cp18-rust/cp18-proxied
  (no notification rows in spec traffic): 0 -> 0.

## Left, and why
- Grading (Submission Graded/Grade Changed/Posted): plan inside the
  shared `grade_student` from its before/after state, across gradebook,
  SpeedGrader and submissions routes. Not started.
- Assignment broadcasts with overrides, observers, concluded courses,
  course/account locales, checkpoints, peer reviews: still fall back.
- Mentions on GraphQL entries; topics with assignments, groups, sections
  or overrides on GraphQL create.
- REST topic update stream item key order/time style (see gate 1).
- Enrollments, conferences, groups, wiki pages, quizzes: not touched.

## Found, outside this family
- Rust version inserts (8 stores) go to the `versions` parent; Rails
  writes `versions_0`. Rows read back the same; tables differ.
- Under the test harness the account default zone is UTC, not Denver
  (`time_parse::account_zone` already handles it).
