# Wave 10 graphql (slot 4)

Wall clock 19:34 to 22:04 UTC 2026-11-26. One target committed; three
additional targets fully implemented and Gate 1/2/3 verified, archived
in `/scratch/wave10-leftovers/graphql/` due to the 45-deep
`commit.lock` queue at timebox end.

## Done (committed)
- `CreateDiscussionEntry` + `GetDiscussionQuery` Group `viewGroupPages`
  panic fix, commit `f29fc3e954b` (+1,550/-10 Rust, +361 gate scripts).
  Moves ~35–40 of 48 cp9 requests (ungraded course/group topics and
  announcements; graded topics, `@mention`/complex HTML sanitization,
  non-threaded replies, and refusals stay on Rails).
  - Ports `DiscussionEntry` insert, `discussion_entry_versions`,
    `discussion_entry_participants`, `discussion_topic_participants`
    unread increments, `StreamItem` YAML + `stream_item_instances`,
    and `DiscussionTopic::MaterializedView#update_materialized_view`
    delayed job (`singleton: "materialized_discussion:{topic_id}"`).
  - Fixes `DiscussionEntryType#attachment` `location=discussion_entry_<id>`
    query param when `file_association_access` is enabled.
  - Fixes a pre-existing `canvas_policy` panic in `GetDiscussionQuery`
    (`ops_discussions.rs`) when evaluating `view_group_pages` on a
    `Group` context (returns `false`, matching `Group#set_policy`).

## Gates (committed Target 1)
1. `SLOT=4 rust/scripts/graphql/w10/create_entry.sh`: 11/11 HTTP
   responses identical (0 diffs) on twin fixtures (teacher root,
   student reply, threaded reply, quote, attachment, announcement,
   group, outsider refused, non-threaded reply, `<script>` HTML
   sanitize, anonymous); `DB ROWS: equal` across entries, versions,
   participants, `StreamItem` YAML, `stream_item_instances`, and
   `delayed_jobs`. 8/8 non-fallback cases `served="rust"`.
2. `both-modes.sh --only "external rust"`:
   - `discussions_reply_attachment_spec.rb`: 9/9 pass external, 9/9
     pass rust (after the `viewGroupPages` Group panic fix on `[1:8]`).
   - `discussions_threaded_spec.rb[1:2:1]`: 13/13 pass in both modes.
   - `discussions_threaded_spec.rb[1:2:2]`: 12/12 pass in both modes.
   - `discussions_split_screen_spec.rb[1:7:1]`: 1/1 pass in both modes.
   - `announcements_student_spec.rb[1:1:7]`: 1/1 fail in both modes
     (pre-existing parity match).
   - `discussions_show_page_specific_user_spec.rb[1:1:1:1]`: 5/5 pass
     (1 pending) in both modes.
3. Gate 3 (`canvas-rust-test-server-4` logs during Gate 1+2):
   23 `served="rust"`, 18 `served="proxy"` (11 `html sanitize` for
   `@mention` posts, 4 `graded topic`, 1 `complex stream item`,
   1 `non-threaded reply`, 1 `not found`).

## Verified ready to land (`/scratch/wave10-leftovers/graphql/`)
All three below were built and passed Gate 1, Gate 2, and Gate 3 in
slot 4, then archived cleanly because the shared `commit.lock` queue
reached 45 waiters (~2h drain) at 2h28m elapsed:
1. `CreateDiscussionTopic` (56 cp9 reqs, `create_discussion_topic/`):
   edit_v2 + educator dashboard variants for ungraded Course/Group
   topics and Announcements (`specificSections`, lock prefs,
   `delayed_post_at` job, `file_id`, `StreamItem`, participants).
   - Gate 1 (`create_topic.sh`): 13/13 identical, `DB ROWS: equal`
     (9 topics), 12 `served="rust"`, 1 outsider fallback.
   - Gate 2: `discussions_new_page_spec.rb[1:1:1]` 8/8, `[1:1:2]`
     22/22, `educator_announcement_creation_spec.rb` 6/6 (36/36 pass in
     both modes).
   - Gate 3: 34 `served="rust"`, 7 intentional fallbacks (3 not found,
     2 non-admin locked msg, 1 assignment, 1 groupCategoryId).
2. `getCoursePeopleQuery` (29 cp9 reqs, `course_people/`):
   `CourseType#usersConnection` + enrollments with Full/Sections/
   Limited/SectionsLimited visibility, `StudentViewEnrollment`
   exclusion, `can_add_pronouns` gate, search, role filters, and
   deterministic tie guard on untied Rails ASC sorts (`sis_id`,
   `login_id`, `section_name`, `role`, `total_activity_time`).
   - Gate 1 (`course_people.sh`): 12/12 identical, 10 `served="rust"`,
     2 intentional `non-deterministic asc tie` fallbacks.
   - Gate 2: `people_spec.rb[1:1:26:1]` 10/10 pass in both modes
     (124s external vs 30s rust).
   - Gate 3: 35 `served="rust"`, 6 `non-deterministic asc tie`.
3. `GetDiscussionQuery` + `GetStudentEntriesDiscussionQuery` fallbacks
   (19 cp9 reqs, `disc_fallbacks/`): exposes
   `Policy::topic_overridden_dates` in `crates/policy/src/discussion_topic.rs`,
   checks attachment lock state before falling back on foreign contexts
   (13 reqs), and uses `topic_overridden_dates` for student lock/unlock
   overrides (4 + 2 reqs).
   - Gate 1 (`disc_fallbacks.sh`): 7/7 identical, 7/7 `served="rust"`.
   - Gate 2: `speedgrader_discussion_submissions_spec.rb[1:2:1]` 1/1,
     `discussion_topic_show_spec.rb[1:12:4,5,8:3,8:4]` 4/4 (5/5 pass in
     both modes).
   - Gate 3: 30 `served="rust"` on `GetDiscussionQuery` (0 locked
     attachment, 0 student lock override) and 30 `served="rust"` on
     `GetStudentEntriesDiscussionQuery` (0 fallbacks).

## Remaining targets (from `cp9-ids/graphql-proxied.txt`)
- Land the 3 verified targets above first (~104 cp9 reqs).
- `UpdateDiscussionTopic` (41): can share `CreateDiscussionTopic`
  helpers and serializer.
- `GetAssignments` (32): large multi-domain query (deferred since w9).
- `GetStudentAssignment` (18), `GetCourseModulesForPeerReviews` (14),
  `GetStudentAssignmentWithReviewerSubmission` (13),
  `CreateStudentSubmissionComment` (13, peer review participation).
- `SetOverrideScore` (12): blocked on `Auditors::GradeChange` write.
- `GetEducatorCourses` (12) + `Update/Delete/RestoreDiscussionEntry`
  (9+4+2) + `subscribeToDiscussionTopic` (2): draft Gate 1 scripts
  saved in `/scratch/wave10-leftovers/graphql/scripts/`.

## Security
- `CreateDiscussionEntry` checks `DiscussionTopic` `:read` and `:reply`
  (plus `:attach` and attachment `user_id == current_user` ownership)
  via `canvas_policy` before any write; outsiders and refused users
  fall back to Rails and receive Rails' exact refusal.
- `CreateDiscussionTopic` (archived) checks context `:read` /
  `:create_forum` / `:create_announcement`, section-restricted
  visibility, anonymous-discussion permission, and attachment ownership
  before writing.
- `getCoursePeopleQuery` (archived) enforces `Course` `:read`,
  `:read_roster`/`:view_all_grades`/`:manage_grades`, section-limited
  visibility, `:read_sis`/`:view_user_logins`/`:read_email_addresses`
  for search and field exposure, `:read_reports` for activity metrics,
  and `can_add_pronouns` account setting.
- `GetDiscussionQuery` `viewGroupPages` returns `false` on `Group`
  contexts matching `Group#set_policy` (never widens access).
