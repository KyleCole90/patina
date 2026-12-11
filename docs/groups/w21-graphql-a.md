# Wave 21: graphql-a (slot 4)

Area: `rust/crates/web/src/routes/graphql.rs` and
`rust/crates/web/src/routes/graphql/{doc,exec,helpers,introspection,ops_batch2,ops_batch3,ops_dashboard,ops_discussions,ops_extra,ops_grading,ops_inbox_outcomes,ops_modules}.rs`
(A–M split; `graphql-b` owns N–Z: `ops_people.rs`..`variables.rs`),
plus supporting DB queries in `rust/crates/db/src/{graphql_rows,graphql_grading,graphql_modules_rows}.rs`
and pure HTML helpers in `rust/crates/a11y/src/user_content.rs`.

## Summary Counts

| Metric | Before (`be5a2440620`) | After | Delta |
|---|---:|---:|---:|
| Unregistered GraphQL routes (`route-coverage.tsv`) | 0 | 0 | 0 |
| `cp20-rust` proxied GraphQL hits | 1 | 0 | -1 |
| `cp20-proxied` GraphQL hits | 0 | 0 | 0 |
| `Fallback(` in `graphql.rs` (incl. 1 doc comment) | 18 | 13 | -5 |
| `Fallback(` in `graphql/doc.rs` | 0 | 0 | 0 |
| `Fallback(` in `graphql/exec.rs` | 0 | 0 | 0 |
| `Fallback(` in `graphql/helpers.rs` | 13 | 11 | -2 |
| `Fallback(` in `graphql/introspection.rs` | 0 | 0 | 0 |
| `Fallback(` in `graphql/ops_batch2.rs` | 22 | 14 | -8 |
| `Fallback(` in `graphql/ops_batch3.rs` | 17 | 14 | -3 |
| `Fallback(` in `graphql/ops_dashboard.rs` | 28 | 15 | -13 |
| `Fallback(` in `graphql/ops_discussions.rs` | 35 | 22 | -13 |
| `Fallback(` in `graphql/ops_extra.rs` | 17 | 0 | -17 |
| `Fallback(` in `graphql/ops_grading.rs` | 64 | 32 | -32 |
| `Fallback(` in `graphql/ops_inbox_outcomes.rs` | 29 | 24 | -5 |
| `Fallback(` in `graphql/ops_modules.rs` | 18 | 12 | -6 |
| **Total `Fallback(` in A–M files** | **261** | **157** | **-104 (-39.8%)** |

(`git grep -c 'Fallback('` counts 1 doc-comment match in
`graphql.rs:9`; code-only counts are **260 -> 156**, **-104**.
At wrap-up on `2e64355850e`, commits 1–5 are landed on `rust-port`
at **176** (`-85`, `-32.6%`; code-only 175) and commit 6 is queued
as `req.1796943945814225791.jXAk` for the final `-19` -> **157**.)

`cp20-rust` proxied hit closed (`1 -> 0`):
- `MarkSubmissionCommentsRead` (`graphql: document outside the
  ported fields`): ported in `a38d2f14569` along with observer
  `SpeedGrader_LtiAssetReportsQuery` parity and `X-Canvas-Meta
  ge=t/f` stamping.

## Changed

Commits landed on `rust-port`:

1. **`a38d2f14569`** — `graphql: MarkSubmissionCommentsRead, observer LTI, ge= meta`
   - Closed the last check-suite proxied GraphQL hit
     (`MarkSubmissionCommentsRead`), fixed observer
     `SpeedGrader_LtiAssetReportsQuery` parity, and stamped
     `X-Canvas-Meta ge=t/f`.
   - `Fallback(` delta: `ops_batch3.rs` 17 -> 14 (-3).
2. **`a76cc08301c`** — `a11y: add html5ever discussion mention helpers`
   - Added infallible `extract_discussion_mention_ids` and
     `rewrite_discussion_mentions` plus unit tests in
     `rust/crates/a11y/src/user_content.rs`.
3. **`147a4a913d1`** — `graphql: anon persisted queries, tokens, dashboard, modules`
   - Ported anonymous persisted queries (all 6 manifest docs),
     unscoped access tokens, no-referer login redirect, removed
     dead duplicate handlers in `ops_extra.rs` (17 -> 0),
     `GetUserCourses` / `GetUserCourseStatistics` for other
     visible users and observer cookies, `helpers::resolve_avatar_url`,
     `UpdateWidgetDashboardConfig` validation + `HashWithIndifferentAccess`
     YAML serialization, student module overrides (`ops_batch2.rs`),
     and `GetAssignmentsQuery` grading periods + DA overrides
     (`ops_modules.rs`).
   - `Fallback(` delta: -41 across `graphql.rs` (-5), `helpers.rs`
     (-2), `ops_extra.rs` (-17), `ops_dashboard.rs` (-11),
     `ops_batch2.rs` (-8), `ops_modules.rs` (-4), net after
     keeping shared-signature boundaries clean.
4. **`78fb2ec58d4`** — `graphql: discussion mentions, entry links, avatars, rubrics`
   - Ported all 5 discussion mention rewrite paths via
     `canvas-a11y`, rich-content entry links, custom/Gravatar
     avatars, non-integer `userSearchId`, missing topics in
     `ops_discussions.rs`, and `SharedCourseRubricQuery`
     other-course rubrics in `ops_inbox_outcomes.rs`.
   - `Fallback(` delta: `ops_discussions.rs` -11,
     `ops_inbox_outcomes.rs` -4 (-15).
5. **`98fdec4e73f`** — `graphql: section-limited grading, schemes, comment sanitize`
   - Ported all 4 section-limited grading visibility sites, 6
     grading-standard sites via `grading_config_rows::score_to_grade`,
     comment HTML sanitization / avatars / attachments, rubric
     `hide_points`, comment bank visibility, and deleted-assignment
     `Policy` read checks across `ops_grading.rs` and
     `graphql_grading.rs`.
   - `Fallback(` delta: `ops_grading.rs` 64 -> 44 (-20).
6. **Queued (`req.1796943945814225791.jXAk`)** — `graphql: port 19 more A-M grading/modules/discussions/dash` *(snapshotted in `/scratch/wt/commit-queue`; verified Gate 1 19/19 PASS and clean `--lib` test compile in the 13-commit stack; awaiting lock-holder drain after quota wrap-up)*
   - Eliminated 19 more `Fallback(` sites (`176 -> 157`):
     - `ops_grading.rs` (-12): `GetCourseAssignmentsAssetReports`
       404 on invalid/missing `studentId` and empty connection on
       invalid `gradingPeriodID`; `GradebookStudentQuery` outside
       grading periods (`course_score: true`) and late `enteredGrade`
       via `submissions_grading::score_to_grade`;
       `GradebookSubmissionCommentsQuery` lazy `courseId` errors;
       `GetAllocationRules` `MIN_SEARCH_TERM_LENGTH = 2` error
       payload; `GetPeerReviewAssignment` `sub_body` HTML rewrite and
       `User#short_name` `COALESCE(short_name, name)` parity fix;
       `GetReviewerSubmission` `root_id_arg` invalid IDs; `GetRubric`
       invalid `submissionID` and `courseID` error bubbling (with
       `FragmentSpread` support in `helpers::field_path_pos`).
     - `ops_discussions.rs` (-2): `GetDiscussionEntrySubentriesQuery`
       invalid and missing `relativeEntryId` errors.
     - `ops_dashboard.rs` (-2): `GetUserAnnouncements` locked
       announcements (`can_view: true`) and `anonymous_state`
       author visibility via course roles.
     - `ops_modules.rs` (-2): `GetModuleItemsQuery` section-limited
       admins (`EnrollmentVisibility`) and non-grader admins
       (`SubmissionSearch` rules).
     - `ops_inbox_outcomes.rs` (-1): `SharedCourseRubricQuery`
       invalid `rubricId` error payload.

## Gates

All gates ran on slot 4 against the incremental `--profile gate`
musl binary.

- **Write safety** (`python3 rust/scripts/write-safety/check.py`):
  `0` new findings in A–M files (1 pre-existing finding at
  `ops_inbox_outcomes.rs:3642` in `update_conversation_participants`
  via `inbox_participant_json` -> `inbox_user_json` avatar fallbacks;
  kept because `inbox_user_json` is a shared sync signature with
  `graphql-b`).
- **Unit tests**: `cargo test -p canvas-a11y --lib` **24/24 passed**.
- **Gate 1 (HTTP + `X-Canvas-Meta ge=t/f` + DB row diff, slot 4)**:
  - Batch 1 (`a38d2f14569`): **31/31 PASS**, 31/31 Rust-served, 0 DB diffs.
  - Batch 2 (`147a4a913d1`): **35/35 PASS**, 35/35 Rust-served, 0 DB diffs
    on `UpdateWidgetDashboardConfig` (`--rows`), custom + Gravatar URLs
    verified byte-for-byte with `avatars` enabled.
  - Batch 5 (`147a4a913d1`): **12/12 PASS**, 12/12 Rust-served.
  - Batch 3 (`98fdec4e73f`): **21/21 PASS**, 21/21 Rust-served.
  - Batch 4 (`78fb2ec58d4`): **5/5 PASS**, 5/5 Rust-served.
  - Batch 6 (`req.1796943945814225791.jXAk`): **19/19 PASS**, 19/19 Rust-served.
- **Gate 2 (RSpec external vs rust, slot 4)**:
  - `student_comment_spec.rb`: **9/0** external vs **9/0** rust.
  - `asset_processor_spec.rb`: **2/0** external vs **2/0** rust.
  - `context_modules_student_spec.rb`: **94 examples / 1 failure** external (716s)
    vs **94 examples / 1 failure** rust (340s) — identical pre-existing failure;
    Gate 3: **204/204 `served="rust"`**, **0** GraphQL fallbacks.
  - `gradebook_commenting_spec.rb`: **4/0** external (115s) vs **4/0** rust (28s).
  - `discussion_entry_restore_spec.rb`: **6/0** external (41s) vs **6/0** rust (33s).
- **Gate 3 (fallback log check)**: **0** proxied GraphQL requests across
  Gate 2 runs (`cp20-rust` GraphQL hits `1 -> 0`).
- **Gate 4 (negative control via `rust/scripts/gate4.sh`)**:
  Mutated `ops_extra.rs` course name to `"MUTATED_COURSE_NAME"` and ran
  Batch 2 Gate 1: baseline PASS -> mutant FAIL with exact diff
  (`"B2 Public Course"` vs `"MUTATED_COURSE_NAME"`) -> reverted binary PASS.

## What Is Left (157 `Fallback(` matches = 156 code + 1 doc comment)

1. **Structural GraphQL dispatch, projection, variable coercion, and
   error-location/500 guards (24 matches: 1 doc + 23 code)** —
   `graphql.rs` (13), `helpers.rs` (11):
   - Unported operations / fields outside ported documents, projection
     parse & directive guards, non-object or uncoercible variables,
     `CreateDiscussionEntry` subject ID, login redirect with session
     state, scoped access token checks (`auth-jwt` / OAuth scope table),
     `node(...)` of another type, and `IDLoader` `KeyError` / >i64
     500 paths.
   - Owner: GraphQL core (`graphql-a` + `graphql-b` for `variables.rs`),
     `auth-jwt` for OAuth token scopes.
2. **Grading: moderated grading, sub-assignments, LTI asset processors,
   rubric YAML/versions, Kaltura media, differentiated students (32)** —
   `ops_grading.rs` (32):
   - Moderated submission comments / anonymized assessor / `get_rubric` /
     moderated submission sets & pagination (7); active LTI asset
     processors (2); sub-assignment `points_deducted` / missing
     sub-submissions (4); rubric YAML/BigDecimal decode & version lookup
     & non-active association (8); Kaltura media & locked attachments &
     peer-review media/description locks (5); non-teacher comment
     visibility, anonymous `quiz_lti`, multi-version history,
     differentiated assigned students, and error-position guards (6).
   - Owner: `submissions` / `rubrics-misc` / `lti-tools` + `graphql-a`.
3. **Inbox & Outcomes: shared sync avatar helper, conversation
   attachments/media, outcomes tree/node types, address book pagination
   (24)** — `ops_inbox_outcomes.rs` (24):
   - `inbox_user_json` custom/Gravatar avatars (2 — sync signature
     shared with `graphql-b` `ops_reads.rs`); conversation attachments,
     media, `attachment_associations`, `createdBefore`, non-string/array
     `inbox_labels`, context types (8); `LearningOutcomesGroupQuery`
     node types / invalid `rootGroupId` / context types (7); rubric
     BigDecimal/data/context (3); address book cursor / >20 items /
     non-root `sisId` (3); `id argument position` (1).
   - Owner: `graphql-b` (for async `inbox_user_json` signature
     migration), `inbox` / `outcomes` / `rubrics-misc` + `graphql-a`.
4. **Discussions: student assignment/checkpoint overrides, locked &
   module-locked attachments/topics, drafts, conditional release,
   non-course/group contexts (22)** — `ops_discussions.rs` (22):
   - Student assignment & checkpoint override rows (6); locked /
     module-locked attachments & topics (4); missing/unsupported
     course/group contexts (5); `conditional_release` account flag (2);
     drafts filter, unparseable `unreadBefore`, and mutation/edge guards (5).
   - Owner: `discussions-pages` + `assignments` + `graphql-a`.
5. **Dashboard: homeroom/K5, checkpoints/SubAssignment, temporary
   invitations, ISO-8601 date error forms, non-hash widget config (15)** —
   `ops_dashboard.rs` (15):
   - Homeroom course, K5 `menu_courses`, temporary invitations, missing
     domain root account (4); discussion checkpoint `seconds_late` &
     `SubAssignment` (2); `GetUserCourseWork` / `GetUserCourseStatistics`
     date parse forms & error positions (4); `widget_dashboard_config`
     non-hash/error forms & miscellaneous guards (5).
   - Owner: `courses` / `users` + `graphql-a`.
6. **Student modules & LTI asset reports (28)** — `ops_batch2.rs` (14),
   `ops_batch3.rs` (14):
   - `ops_batch2.rs`: mastery paths, observer student items, file/LTI/
     unsupported item types, missing content rows, override-only /
     checkpoint assignments, teacher student-query submissions (14).
   - `ops_batch3.rs`: group/discussion LTI asset reports & created_at
     ties, multi-processor / tool env overrides (8); observer
     `GetModulesStudentQuery`, module stats checkpoints/overrides,
     hidden content items, progression requirement YAML shapes (6).
   - Owner: `modules` / `lti-tools` + `graphql-a`.
7. **Modules admin/non-admin queries & Rails bug (12)** — `ops_modules.rs` (12):
   - `GetFilesQuery` non-admin visibility (`ops_modules.rs:1475`):
     **kept intentionally** — live probe against Rails confirmed Canvas
     Rails itself raises a SQL 500 (`attachments.visibility` instead of
     `visibility_level` in `app/graphql/interfaces/files_connection_interface.rb:63`)
     and creates an `ErrorReport`.
   - Remaining 11: `GetModulesQuery` / `GetModuleItemTitlesQuery` /
     `GetModuleItemsQuery` non-admin & observer paths (4);
     `ReorderModuleItems` `could_be_locked` (1); File thumbnail/media,
     sub_assignments, group discussion `canUnpublish`, checkpoint
     discussion, unknown item type, and item without `content_id` (6).
   - Owner: `modules` + `graphql-a` (and upstream Canvas Rails for
     `files_connection_interface.rb:63`).
