# w17 notify-b (slot 12)

2026-12-04. Base 1749c3fef0a. Log: /scratch/wave17-leftovers/notify-b/LOG.md.

## What changed
- `ce9e24ca45d` shared:
  - `notify_store`: topic subscribers (`DiscussionTopic#subscribers`
    before `filter_message_users`), course admins, forum readers
    (`filter_users_by_permission(:read_forum)`), `short_name`.
  - Messages now write `reply_to_name` (`Messages::NameHelper`).
  - `notifications.rs`: planners and templates for New Discussion
    Entry, Announcement Reply and New Discussion Topic.
  - Fix: `plan_announcement` returns nothing for a course that isn't
    available (`send_notification_for_context?`). It used to write
    default policies Rails never writes (GraphQL create and update too).
  - `topic_stream_participants`: stream recipients without the blanket
    notification check, for callers that plan the broadcast.
- `e359f97df22` REST `add_entry`/`add_reply` and topic create send New
  Discussion Entry, Announcement Reply, New Discussion Topic, New
  Announcement and Announcement Created By You. Each plans before the
  first write and sends after the save.
- `6dd18ae0781` REST topic update sends New Discussion Topic when a draft is
  published. Editing an active topic no longer refuses at all (it never
  broadcasts).
- Gate harness: `rust/scripts/notify-b/` (`run_gate.sh disc`, twin
  fixtures, messages/policies/jobs/stream item rows, served counts).
- Templates assume reply-by-email is on (`reply_to_disabled` unset in
  `outgoing_mail.yml`, as in test).

## Gates (slot 12, release musl builds)
- Gate 1, `disc`, 19 cases (entries, replies, group entry, announcement
  replies, topic and announcement create, delayed, unpublished course,
  publish, edit, refused and logged-out POST and PUT):
  - 18/19 HTTP identical; DB rows identical except the publish case.
  - The publish case's HTTP diff and 78 stream-item YAML lines are
    byte-identical in a run with no notification rows: pre-existing.
    `publish` doesn't stamp `last_reply_at` and the stream item's key
    order changes after an update. Its New Discussion Topic message
    matches.
  - Normalized, also pre-existing: Rust writes stream-item times as
    plain times where Rails has TimeWithZone. Each case gets its own
    clock minute: entries under one frozen clock tie on `created_at`.
  - Side b: every request served by Rust except the unpublished-course
    announcement (`discussion_topic inactive course stream`, no write).
- Gate 2, both modes, 0 failures each: discussion_topics_api 245 (also
  after the update change), announcements_api 37, announcements_teacher
  11, discussions_reply_attachment 9, discussions_new_page 59,
  discussions_edit_page 70.
- Gate 4 (own target `/scratch/cargo/w17-notify-b-g4`, entry send
  dropped): the HTTP results stay the same, but the DB diff fails
  with 614 lines only Rails has: the New Discussion Entry and Announcement
  Reply messages, their default policies and their DeliverWorker jobs.
- write-safety `check.py`: 0 before each commit.

## Counts
`Fallback(` over rust/crates: 8,692 before, 8,698 after. The brief's
notif/broadcast grep: 150 before, 156 after. notifications.rs 12 -> 19,
entry_create.rs 33 -> 32, topics.rs 77 -> 77. As in notify-a, a blanket
refusal (any notification row) became narrow ones for unmodeled shapes;
what moved is that course discussion and announcement writes are served
by Rust with notifications on.

## Left, and why
- Grading (`submissions_grading.rs`, 4 sites): Submission Graded/Grade
  Changed/Posted need the before and after state from inside the shared
  `grade_student`, planned before its writes, across gradebook,
  SpeedGrader and submissions routes. Scoped, not started.
- Assignment create/update/overrides, checkpoints: feed types; they
  need dashboard messages turned into stream items.
- Still refused before any write: graded topics with student
  subscribers, anonymous topics, avatars or author email on, group and
  section-specific topics, announcement activation on update.
- GraphQL CreateDiscussionEntry/CreateDiscussionTopic broadcasts
  (graphql-c's files) can reuse `plan_entry` and `plan_new_topic`.
- Enrollments/invitations (Registration category), conferences, groups,
  wiki pages, quizzes: not touched.
- Pre-existing, discussion area: `publish` on REST update doesn't stamp
  `last_reply_at`; stream-item YAML times and key order (see gate 1).
