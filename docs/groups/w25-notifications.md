# Wave 25: notifications

Owner: notifications worker, slot 11. Base: c920e64973f, rebased onto
c9a12603b94 (the courses rewrite of `enroll_users` landed meanwhile).

## Changes

6b244ea1881 `notifications: plan enrollment and topic broadcasts`

- Enrollment broadcasts (`notifications_enrollment.rs`, `notify_enrollment_rows.rs`).
  Enrollment Invitation, Registration, Notification and Accepted follow Rails'
  `Enrollment` broadcast policy, `infer_locale`, `from_name` and the digest
  summaries. Each broadcast is planned before the write and sent after it. These
  fallbacks are gone:
  - `enroll_user with notify=true` (enrollments API)
  - self-enrollment Accepted in the enrollments API and in `users#create`
  - `enroll_users invitation notifications` (courses), except for a user list
    that creates new users: the users are written before the plan could run,
    so that case still falls back (`... for new users`)
  - `offer invitation notifications` (course offer)

  `confirmations#re_send` now uses the same renderer.
- Discussion topic broadcasts: section-specific topics, locked topics
  (`visible_to_admins_only?`), course-group topics, publish-later updates with an
  author, and duplicates now plan in Rust, in both REST and GraphQL. Locked and
  delayed announcements in GraphQL no longer fall back, and GraphQL
  `UpdateDiscussionTopic` publish now plans topics with a past `lock_at` or
  no author. `topic_stream_recipients`
  and its fallback are removed.
- `notify_store`: suspended recipients are skipped, and when default
  notifications are disabled the new default policy is `never`, as in Rails.
- `filter_users_with_section_visibility` (GraphQL) now matches Rails.
- Found by gate 1:
  - Moderators (`read_as_admin`) keep the reply paragraph in locked
    announcement emails.
  - A group topic author who isn't a member of the group is not subscribed,
    in both REST and GraphQL.
  - The Enrollment Notification summary has no trailing newline.

## Gates

- Gate 1: `rust/scripts/w25-notifications/run_gate.sh enroll` (13 cases) and
  `run_gate.sh topic` (8 cases), each including a logged-out case and an
  unauthorized case. All HTTP responses and all DB rows (enrollments, messages,
  delayed messages, policies, jobs, channels) are identical.
- Gate 2: both-modes on announcements, courses, discussion_topics, enrollments
  and users API specs, plus the selenium add_people, discussion_duplications,
  announcements_teacher, communication_channels, discussions edit and new page,
  new_enrollment_ui, self_enrollment and student_registration_page specs. Rust
  passed 1,391/1,391. External had 1 failure in student_registration_page that
  Rust does not have.
- After the rebase: gate 1 (both suites) passes again, and gate 2 on courses,
  enrollments, add_people and discussions_edit_page passes in rust mode.
- Gate 4: a mutation that skips enrollment message sends was caught (the DB rows
  differ).
- Write-safety: the same 185 flags as c9a12603b94, none new.

## Counts

`Fallback(` in `rust/crates`: 752 at c9a12603b94, 745 after (887 -> 879 on
the original base, before the courses rewrite). Net −7: −8 notification
fallbacks plus one new pre-write refusal, `Enrollment Registration outside the
Registration category`. Proxied in the check suite: 0 before and 0 after.

## Left, and why

- Assignment broadcasts (`api_crud` x3, `checkpoint_dates`, `checkpoints`
  "Checkpoints Created", `date_details`) need override and visibility modelling
  (assignment overrides, OVTO). The assignments worker is in the same files.
- Graded, override and group-category topics, group announcements, and the
  GraphQL "CreateDiscussionTopic broadcast notification" pair. Their recipients
  depend on assignment visibility and child topics.
- `notifications.rs` passthroughs (`plan_kinds`, mentions, assignment) and
  `validate_simple_html`. `plan_full` refuses cases Rust can't render (push
  channels, non-email channels, bouncing, policy overrides), so a passthrough
  stays until those renderers exist.
- The `submissions_grading` plan passthroughs and the broken content link on
  `error_pages`. The LTI and SNS sites belong to their owners.
