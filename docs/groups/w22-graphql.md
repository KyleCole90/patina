# Wave 22: graphql (slot 5)

Area: `rust/crates/web/src/routes/graphql*` (graphql-a and graphql-b merged).

## Counts

- Check-suite proxied reasons: **3 -> 0**. The only one left at cp21 was
  `graphql: UpdateDiscussionTopic assignment dates differ` (3 hits in
  `discussions_edit_page_spec`). In a rust-mode run of that file, 1090/1090
  requests were `served="rust"`.
- `Fallback(` in the area: **212 -> 203**. By file: ops_dashboard 15 -> 12,
  ops_discussions 22 -> 18, ops_inbox_outcomes 24 -> 22.
- Two `fb(` sites for "UpdateDiscussionTopic assignment dates differ" in
  ops_wave10 were also removed. Those were the proxied reason. One `fb(`
  remains for the convert-to-graded path; see Left. Counting `Fallback(` and
  `fb(` together, the area went 282 -> 272.

## Commits

- `614a72cfa2b` graphql: port UpdateDiscussionTopic assignment dates
  - With an existing assignment, Rails saves the topic early with the topic's
    own dates. It then saves it again after `UpdateAssignment`, with the
    assignment input's `lock_at` and `unlock_at` (nil when the key is
    absent). `unlock_at=` writes `delayed_post_at` too. Each save applies
    `fancy_midnight` in the course zone, and the second save schedules
    `update_based_on_date` again when those dates changed.
  - The stream item keeps the first save's dates.
  - `save_submittable` (run by the assignment save) sets the topic's
    `workflow_state` from the assignment's published state. The final
    partial save does not overwrite it, so a post_delayed graded topic ends
    up `active`.
  - Added the shared helpers `fancy_midnight_in` and `course_zone`. The
    create path's inline copy now uses them.
- `be1f3463b49` graphql: answer discussion module and file locks
  - GetDiscussionQuery module locks: Rails' `locked_by_module_item?` checks
    every tag, in tag order, and stops at the first open one. Rust now does
    the same through `modules::progression::gated_tag_locks_including_pending`.
    That helper creates and evaluates progressions as Rails does.
  - This replaced the old shortcut. The shortcut skipped the progression
    that Rails creates for a gated module listed before an open module.
  - A module lock now denies the policy rights that need an unlocked topic
    (`reply` and the entry rights). The policy port has no module facts, so
    the handler marks the topic `locked` in the request's facts.
  - Lock text: the `wrapper:` translation escapes the whole sentence, so the
    output is `hasn&#39;t`.
  - Attachments: a locked file from another context, or one gated by a
    module, is settled with `Policy::attachment_locked_for`. Gated modules
    are resolved through the same progression helper.
  - A new default topic participant is stamped with the app clock, as Rails
    does, instead of the database's `NOW()`.
  - `TopicModuleTagLockRow` now carries `tag_id` and `position`.
- `2c437b798c2` graphql: parse dashboard dates as graphql-ruby does
  - Added `variables::iso8601_date_time_at`. It follows `Time.iso8601`: a
    value with an offset uses it, and a value without one is UTC. A bare
    date follows `Date.iso8601(...).in_time_zone`: midnight in the request
    zone.
  - GetUserCourseWork and GetUserCourseStatistics use it.
- `8b72a44356d` graphql: resolve inbox avatar urls
  - Inbox users and participants with an uploaded, external or gravatar
    avatar go through `ops_people::resolve_avatar_url`. It gets the primary
    email and the account's `file_association_access` flag.

## Gates

### Gate 1: Rails vs Rust on slot 5, full public-schema row diff

The scripts are in `rust/scripts/graphql/w22`. Seeds are `seed*.rb`. Cases
are `cases.py`, `cases2.py` and `cases3.py`. Run them with
`FULL=1 SLOT=5 python3 probe.py cases*.py`. The cases cover teacher,
student, outsider and logged-out users.

- **Inbox, cases3:** 4/4 identical. This covers both the external-URL and
  gravatar branches.
- **GetDiscussionQuery locks, cases2:** gated, half-gated, file and
  topic-file cases for student, teacher and outsider. All are identical,
  including the progression rows.
- **Dashboard dates:** stats and course-work, in date, offset and local
  forms. All are identical.
  - With `includeOverdue: true` they differ. `Submission.missing` reads
    Postgres `CURRENT_TIMESTAMP` (wall clock), while the test servers freeze
    the app clock. That is a test artifact: in production the two clocks are
    the same.
- **CreateDiscussionTopic dates:** still proxied (see Left). Rails and the
  proxy match.
- **UpdateDiscussionTopic, cases:** the `discussion_topics` rows, delayed
  jobs and attachments match Rails. These diffs remain, and none of them is
  a topic-row diff:
  - **Stream item YAML key order.** Rails lists attributes in the order they
    were accessed or written: `unlock_at`, `lock_at`, then the mutation's
    writes. Rust uses column order.
    - The same diff exists at HEAD on ungraded content updates, which Rust
      already served. The data deserializes the same.
  - **Assignment version `lock_at`.** For a midnight assignment `lockAt`,
    Rails' version YAML has `.999999999` and Rust has `.999999000`.
    - This is in the assignments area's version writer, and the frontend
      sends end-of-day times. Untouched.
  - **Submissions `updated_at` and the random token column.** These are
    clock and random-value differences.
  - **Synthetic `min-keys` payload.** For a payload with no date or override
    keys (which the frontend never sends), Rust writes a second assignment
    version and Rails does not.
    - For the frontend's full payload, Rails also writes that version.
      Checked with `spec-dates`.

### Gate 2: both-modes on slot 5, check-suite ids, external vs rust

| Spec file | external | rust |
| --- | --- | --- |
| discussions_edit_page_spec | 70/0 | 70/0 |
| discussion_topic_show_spec | 35/0 | 35/0 |
| discussions_reply_attachment_spec | 9/0 | 9/0 |
| discussions_new_page_spec | 59/0 | 59/0 |
| dashboard_course_work_spec | 15/0 | 15/0 |
| dashboard_progress_spec | 6/0 | 6/0 |
| conversations_spec | 20/0 | 20/0 |
| dashboard_inbox_spec | 4/0 | 4/0 |

### Gate 3

In a rust-mode rerun of discussions_edit_page_spec, 1090/1090 requests
were `served="rust"` and 0 were proxied.

### Gate 4

The mutation made UpdateDiscussionTopic write the topic's own `lock_at`
instead of the assignment's. Gate 1 on the mutant failed on the
`discussion_topics` row for `spec-dates` and `spec-dates-override`. The
reverted binary passed.

## Left

- **CreateDiscussionTopic and convert-to-graded, "assignment dates differ".**
  Rails' `CreateAssignment` saves the topic first through `save_submittable`.
  That first save creates the topic and its stream item with the topic's own
  dates and the assignment's publish state. The mutation's `save!` then runs
  with the assignment dates.
  - Porting this means modeling two saves: the stream item, the progress
    jobs, and the assignment's publish state for a delayed topic.
  - No check-suite traffic reaches it.
- **Stream item key order on GraphQL topic updates.** Rails lists attributes
  in access order (see gate 1). Porting it needs a key-order model per input
  key set. The data deserializes the same.
- **Missing course row on GetDiscussionQuery.** Rails returns a 500
  (`NoMethodError` on nil `grants_all_rights?`). That would need validation
  in each of the 15 `resolve_topic_context` callers.
- The wave 21 Left items not touched here still apply:
  - structural graphql.rs and helpers guards;
  - temporary invitations (Rails.cache, cross-shard);
  - progression YAML shapes;
  - the can_duplicate REST shape;
  - checkpoints in a non-UTC zone;
  - LTI, Kaltura, Turnitin and the outcomes service;
  - modules non-admin paths;
  - moderated grading.
