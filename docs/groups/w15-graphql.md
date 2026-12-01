# Wave 15: graphql (slot 5)

Area: `routes/graphql/*`. Parity scripts are in `rust/scripts/graphql/w15/`.

## Commits (cp14 requests moved: 6, with the follow-up)
- `0296f76b6b9` UpdateDiscussionTopic future unlock (3: `unlock date` 2, `initial post` 1). An edit that changes a future date moves an active topic to post_delayed, as `process_future_date_inputs` does. An unchanged future date still goes to Rails, because Rails keeps the topic active. An announcement that goes post_delayed clears its stream items. Outside test mode that clear is a job, so it falls back before any write. Notify now works once a future date is cleared. A topic that requires an initial post is now editable. The delayed post job now names `Announcement` for announcements, on create and on update (it was always `DiscussionTopic`).
- `63e30920714` CreateDiscussionEntry module tag (1). `context_module_action(:contributed)` runs after the entry and its submission are written. Its fallbacks (several module items, a module that publishes final grades, a child topic) are checked before the entry write.
- `b86e55cc345` GetExternalToolsQuery with tools (1). `all_tools_for(placements: [link_selection, resource_selection])` for LTI 1.1 tools, in name then id order. LTI 1.3 tools, more than 100 tools, and names ICU could order differently (non-alphanumeric characters, or names equal except for case) still go to Rails.
- `296c9058de9` AcceptEnrollmentInvitation students (0 moved). The student path now recomputes the final score. The cp14 request now stops at slot 6's shared `enrollment accept with side effects` guard, because the spec's course has an assignment.

## Gates
- Gate 1 (rebased build): `udt.sh` 6/6 in two phases (with and without the announcement notification) and the DB equal: topics, stream items read as YAML, messages, delayed messages, jobs, course touch. `modtag.sh` 5/5, DB equal (entries, submissions, progressions, jobs). `tools.sh` 4/4, including an outsider (`course: null`). `accept_diff.py` student and teacher identical, scores equal. Rust hands the wrong-user case to Rails as an execution error, by design.
- Gate 2 (check-suite ids, 0 failures in both modes): announcements_teacher 11, discussions_edit_page 70, context_modules_progressions 21, dashboard_enrollment_state 12, course_modules2_add_module_items 21, discussions_new_page 59, discussions_threaded 50.
- Gate 3: UpdateDiscussionTopic 36/40 served by Rust. The 4 proxied requests have other reasons: overrides, unpublished, `sync_overrides validation error`, `assignment update test_mode sync SLM edge case`. CreateDiscussionEntry 26/26, GetExternalToolsQuery 1/1, AcceptEnrollmentInvitation 0/1 (slot 6's guard).
- Gate 4: a build without the module action call failed `context_modules_progressions_spec.rb:296` (1 of 21). The committed build passes it.
- `table_tests` passed before the gates.

## Left
- Portable, not done: UpdateDiscussionTopic `topic state: unpublished` (1). It is an unpublished checkpointed topic with section dates: `unpublish!` saves early, the assignment input carries `state: unpublished`, and the checkpoint update path assumes a published assignment. UpdateDiscussionTopic `overrides` (1): graded to ungraded with `assignmentOverrides`. `UpdateAssignment` writes overrides on the assignment it then deletes, so the override rows and versions would have to match.
- Real blockers (no ORDER BY), unchanged from wave 14: GetProgressOverview (7), getCoursePeopleQuery ties (4), GetStudentAssignment (4), gradebook moderated (2), GetAccountNotificationPreferences (10) and Update (2), GetMentionableUsers (1).
- Other owners: RejectEnrollmentInvitation (2) and the student accept (1) stop at slot 6's side-effect guards. REST `enrollments/:id/accept` skips the student score recompute (slot 6's file).
- Found, not fixed (audit item 2): in one harness run, the first graded CreateDiscussionEntry after a server start fell back with `graded topic submit_homework` after the entry insert. Rails then wrote the entry a second time. The next runs did not reproduce it.

## Follow-up: IntrospectionQuery (1 cp14 request)
- `f66b84dc3ab` serves GraphiQL's exact `IntrospectionQuery` document (no variables) from `routes/graphql/introspection/response.json`. `rust/scripts/graphql-introspection/regen.sh` generates that file from a Rails test server. The answer doesn't vary: `CanvasSchema` has no `visible?` hooks and no flag-dependent fields, and an account admin and a student got byte-identical answers. A logged-out call is a 401 before dispatch. A different introspection document, a token, or masquerading still goes to Rails.
- Staleness: `inputs.sha256` records a hash of `app/graphql/**/*.rb`, and the lib test `introspection::tests::inputs_hash_matches` fails when that hash changes. `73f5c7506bd` adds the test to `commit-guard.sh`, so the next queued commit fails loudly (a shared change). I didn't use `schema.graphql`: it is generated elsewhere and already differs from what this repo's Rails serves (95 lines, e.g. `AccountDomain` types that aren't in this repo). The known gap is enum values read from constants outside `app/graphql` (for example `Assignment::ALLOWED_GRADING_TYPES`): the hash misses a change there, and only a regen or `http_diff.sh` would show it.
- Gate 1: `http_diff.sh` 4/4: admin and student byte-identical (900,247 bytes) and served by Rust, logged out 401 identical, another document proxied and identical. Gate 2: graphiql_spec 1/1 in both modes. Gate 3: IntrospectionQuery 1/1 served by Rust. Gate 4: changing `queryType.name` in the stored file made the admin and student cases DIFF (2/4). Adding a field to a scratch edit of `app/graphql/types/course_type.rb` (reverted, never committed) failed `inputs_hash_matches`.

| Cost | |
|---|---|
| Wall time | 2026-11-30 ~21:00 to 00:45 UTC (Dec 1) |
| Ruby lines covered | graphql 30,855 (route-groups.md) |
| Rust lines (crates) | +158 / -24 over the 4 commits; introspection +78 Rust plus the 900 KB generated answer |
| Shared-layer changes | `commit-guard.sh` runs `introspection::tests` (`73f5c7506bd`) |
| Slowed by | 15 to 20 min release builds. `build.sh` could not overwrite the binary the running server held open, so one round tested an old binary until I switched to copy-then-rename. |
