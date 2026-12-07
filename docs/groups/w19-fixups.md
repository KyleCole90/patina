# w19 fixups

Existing Rust bugs that wave 18 found but did not fix: each one was a
response or DB write Rails would not produce. Slot 4. Gate 1 is
`rust/scripts/fixups/run.sh <set>` (sets: versions, lti, pics, disc,
creates, quiz, outcomes, agroups, gp, tab, all). It diffs both servers'
responses and every public table, and compares version yaml as data.

## What changed

- `91b8c173ce2` **Gate 1 harness** (`rust/scripts/fixups/`).
- `1c2e8a58ffc` **jobs: GradingPeriodGroup job.** Adds `grading_period_group_recompute_course_scores`, the job production's `handle_asynchronously :recompute_course_scores` queues.
- `af0ffc3abf5` **Versions go to their partition.** canvas_partman writes `versions_<id / 5,000,000>`. `assignment_versions::versions_table` names the partition, and every `INSERT INTO versions` uses it. The quiz inserts moved in `ab9c5b9f413`, because that commit also changes `quizzes_store.rs`.
- `00bfdc1946e` **LTI resource_selection.**
  - The course `lti_context_id` is now saved after the assignment checks, which can still hand the request to Rails. Rails reaches `opaque_identifier_for` only after them.
  - The launch access log now writes Rails' view row: `action_level` view, the tool's `display_name`, the membership type, and no `participate_score`.
- `c62193cca19` **Profile pictures.** `/profile/profile_pictures` and `/api/v1/users/:id/avatars` create the "my files" and "profile pictures" folders and touch the user, as `@user.profile_pics_folder` does.
- `23d2da375e1` **Discussions.**
  - Mark-read stores stream item read state for `DiscussionTopic`.
  - Access logs name an announcement `discussion_topic_N`, because `asset_string` uses the base class.
  - Topic create and update log the participate access that `process_discussion_topic` logs.
- `e2bc609ccf6` **Pages.** Page create and update log the participate access.
- `91eb1685650` **Outcomes.** A new subgroup leaves `root_learning_outcome_group_id` NULL, as Rails does.
- `4b8fd6f5747` **Score recomputes.** See "Production semantics" below.
  - In test mode, assignment group create, update, reorder and destroy, and grading period set and period writes, now recompute inline.
  - Web assignment create now writes the post policy, version, touches and submissions that API create writes, through the shared `assignments::NewAssignmentSave`.
  - API group destroy recomputes before it deletes the group, as the controller does. The web destroy does not recompute, also as in Rails.
  - A grading period set save that changes no attribute writes nothing.
  - Totals from weighted grading periods store `dropped: null`.
  - An after_save recompute computes score statistics from the pre-request scores. Rails' `update_score_statistics` reads on the secondary connection inside the save's transaction, so it sees the old scores. (`RecomputeFrom::AfterSave`.)
- `ab9c5b9f413` **Quiz build_assignment.**
  - A graded quiz with no assignment gets one on its first edit (`did_edit`'s save runs `build_assignment`), with its post policy, touches and submissions.
  - API quiz create now runs the same save callbacks.
  - A quiz that has overrides or module items goes to Rails before any write.
- `349e6479e94` **External tool nav tab.**
  - `Page::active_tab` is now `Option<Cow<'static, str>>`. `rust/scripts/fixups/active_tab_codemod.py` rewrote the 159 fixed-name sites in 67 files from the compiler's E0308 spans.
  - The course tool launch marks `context_external_tool_N` active.
  - The launch page sets `NEW_USER_TUTORIALS`.
  - The launch page's last breadcrumb has no link.

## Production semantics

Rails calls these recomputes through `delay_if_production` (or, for
`GradingPeriodGroup`, `handle_asynchronously` only in production). They run
inline in tests and are queued in production. Rust now does the same, keyed on
`test_mode`:

| Mode | Assignment group writes | Grading period writes |
| --- | --- | --- |
| test mode | Recompute inline, like the spec harness's Rails | Recompute inline, like the spec harness's Rails |
| production | Queue `recompute_student_scores:<course>` | Queue the same jobs as before; a weighted change queues `grading_period_group:recompute:GradingPeriodGroup:<gid>` |

Inline cases that the Rust `SubmissionLifecycleManager` can't model (for
example, module blockers) go to Rails before any write.

## Gates

- **Gate 1**: `run.sh all` gives 41 of 52 identical. The remaining diffs are in Left below, plus noise from the `xlog_location` in a delayed job's handler.
- **Gate 2** (`both-modes.sh --only "external rust"`, slot 4):
  - Items 1-6, 16 files: `assignment_groups_api`, `discussion_topics_api`, `pages_api`, `wiki_pages_api`, `outcome_groups_api`, `quizzes_api`, `quiz_questions_api`, `grading_periods_api`, `user_profiles_api`, and the selenium `assignments_group`, `assignments`, `quizzes_question_creation`, `grading_standards_mgp`, `admin_avatars`, `context_modules_external_tools`, `discussion_topic_show`.
  - Item 7, 4 files: `gradebook_post_grades_to_sis`, `context_modules_menu_tools`, `assignments_index_menu_tools`, `context_modules_external_tools`.
  - Every Rust failure also fails with Rails alone, so there are 0 Rust-only failures. `quizzes_question_creation` fails 19/19 in both modes because the slot has no canvas-rce-api.
- **Gate 4** (`gate4.sh`):
  - A mutant that undid the partition, profile folder, read state and grading-period set fixes dropped gate 1 to 30/52. The diffs were in `versions` vs `versions_0`, `folders`, `stream_item_instances` and `grading_period_groups`.
  - Removing the tool tab line brings the nav and env diff back.
- **Write safety**: `check.py` reports 0 fallbacks after a write.

## Counts

- `Fallback(` sites: 6914 at c91db259875, 6917 after. The 3 new sites are pre-write refusals for inline paths that are not ported: `NewAssignmentSave::plan`'s SLM blockers, grading period SLM blockers, and quiz `build_assignment` with overrides or module items.
- Proxied hits (`proxied-hits.py` on cp18-rust and cp18-proxied): none of the touched routes were proxied for these reasons, and the new reasons had 0 hits, so the before and after counts for these sites are both 0. The items were wrong writes on Rust-served requests, not fallbacks.

## Left

- The `nav tool show` LTI 1.1 form puts its fields in a different order. Rails' `generate_params_deprecated` path emits the oauth fields first, and Rust emits them sorted. The signature is still valid. The resource_selection page already matches.
- Topic create writes `stream_items.data` yaml and `discussion_topic_materialized_views` placeholders that differ from Rails. These are pre-existing and outside this family.
- When the first question changes the points of an existing quiz assignment, Rails recomputes grades (`update_grades_if_details_changed`), which also touches the student's `users.updated_at`. Rust syncs the points without recomputing.
- Rails' inline SLM writes `submissions.created_at` and `updated_at` with SQL `now()`, the real time under Timecop. Rust uses the request clock. The two match in production.
- The classic (web) quiz create still skips the new assignment's save callbacks that API create now runs. This was not gated.
- Grading period set destroy and the legacy course grading-period cleanup still queue jobs in test mode. They had no gate-1 case.
