# Wave 22: quizzes, respondus, polls/AI experiences

Owner: quizzes area (slot 11). Base `e132e0b48a8`.

## Counts

| | before (cp21 tail) | after |
|---|---|---|
| `Fallback(` in `routes/quizzes*` | 111 | 101 |
| `Fallback(` in `routes/respondus*` | 49 | 48 |
| `Fallback(` in `routes/polls_ai*` | 17 | 16 |
| **total** | **177** | **165** |
| cp21 proxied hits in area | 0 | 0 (gate 2: no proxy lines in the Rust log) |
| unregistered routes | 0 | 0 |

The count is net. The take decoration and quiz destroy added narrow fallbacks
for data Canvas never writes; those are counted in the 165.

## What changed (`2372099f2e6`)

- **AMS quizzes page** (`quizzes/ams_page.rs`): `ams_integration_enabled?` (the
  root's `ams_root_account_integration` and the course's
  `ams_course_integration`). It covers index and show, logged in and anonymous,
  and renders `render_ams_service` with no authorization, as Rails does. This
  removes 3 fallbacks.
- **Enhanced rubrics on quizzes#show**: `enhanced_rubrics_assignments_js_env`
  (`ASSIGNMENT_ID`, rubric env, `ACCOUNT_LEVEL_MASTERY_SCALES`, `COURSE_ID`,
  `ROOT_OUTCOME_GROUP`) plus the mount point. The fallback is gone.
  `assignments::rubric_views` is now `pub(crate)`.
  `question_banks::root_outcome_group_json` holds the shared root-group
  find-or-create.
- **Quiz destroy (API and web)**: `ContentTag.delete_for` for active module
  items (via `modules::destroy_tag_db`), graded submissions, conditional
  release and the assignment cascades, through
  `common::{QuizTagsDestroy, guard_quiz_assignment_destroy, destroy_quiz_assignment}`.
  The changes also fix several parity bugs:
  - The web destroy never deleted a practice quiz's module tags.
  - Neither destroy ran `after_save :touch_context`.
  - The version yaml's key order differed from Rails (`soft_delete_quiz` now
    takes the leading keys).
  - The course score statistics were computed before the scores were
    recomputed.
  - The web destroy lacked `cache_buster` headers.
- **Take decoration** (`take_page.rs`): `QuizQuestionBuilder` for
  fill-in-multiple-blanks (the `<input>` heredoc), multiple dropdowns (`<select>`
  with an `Array#inspect` of options) and calculated questions (`sample`, and
  `I18n.n(round_if_whole)` with `number_to_delimited`). It also covers
  `String#sub` replacement escapes and the `shuffle_quiz_data!` rules, and
  removes "dynamic question type" and "missing quiz_data".
- **Take/start/preview parity**:
  - submission event JSON goes through `escape_html_entities` (whole seconds);
  - `log_asset_access(..., "participate")` via
    `quizzes_store::log_asset_user_access_level`;
  - the web take links the online_quiz submission;
  - a new preview's `submission_data` is a plain Hash, and its `published_at`
    values are an aliased `TimeWithZone`;
  - the take POST sends `cache_buster` headers.
- **Module-override visibility**: `quiz_visible_to_user` and
  `new_quiz_visible_to_user` are now async. With module overrides they run
  `visible_to_everyone` (course override, or a module without overrides), then
  `DifferentiableAssignment.filter` over the existing visibility SQL ports
  (`modules_rows::visible_{quiz,assignment}_ids_for_students`). This removes 2
  fallbacks. `dashboard/activity.rs` changed only for the new signature.
- **Already-graded raises** (`submit.rs`): Array `submission_data` raises
  `TypeError` (complete) or `AlreadyGradedError` (grade outstanding) as Rails'
  500.
- **Respondus with the plugin off**: the middleware passes through to Rails'
  router, so Rust renders its routing 404.
- **Polls/AI experiences ids**: `api::find::find_id` / `api::find::course_id`
  (sis ids, `0~id`, oversized ids) instead of local parsing.

## Gates

- Gate 1: `rust/scripts/w22-quizzes/run.sh all`, with sets polls, respoff, ams,
  rubrics, destroy, graded and take. It covers teacher, student, outsider and
  logged-out users, does a full DB row diff on writes, and scored 84 of 85
  identical. The one difference is `show graded data s`: Rust still proxies
  that page to Rails, and the error_reports row records the proxy's
  `HTTP_X_FORWARDED_FOR`.
- Gate 2 (`both-modes.sh --only "external rust"`, SLOT=11, check-suite ids)
  covered 19 files with 0 failures in both modes:
  - quizzes_api, quiz_submissions_api, quiz_submission_events_api,
    quiz_submission_users, quiz_assignment_overrides and
    quiz_submission_questions_api;
  - polls, poll_choices and poll_sessions;
  - selenium quizzes_taking, quizzes_take_quiz_student, quizzes_teacher,
    da_quizzes, quizzes_question_creation_regressions,
    quizzes_index_assign_to, quizzes_student, quizzes_observer,
    quizzes_question_banks and ai_experiences_index.
- Gate 4: mutating the FIMB input width gave 0 of 3 take cases identical.
- write-safety/check.py reports nothing in these files.

## Left (165 sites, by owner)

- **modules (6)**: these are the student-side dates and visibility under
  module overrides. `overrides_for_assignment_and_user` with module overrides
  is not ported.
  - `common.rs`: `dates_hash_visible_to with module overrides`,
    `quiz locked_for module check`;
  - `show_page.rs`: `module overrides`, `module overrides with Noop overrides`;
  - `module_action.rs`: `module locks`;
  - `stats_reports_api.rs`: `quiz_submission_users module overrides`. This one
    never fires: `active_overrides_for_quizzes` never returns module overrides,
    so the endpoint ignores them. That is a real gap, owned by modules.
- **lti-tools (5)**: `new_quizzes.rs` signed LTI launch and banks (3),
  `show_page.rs` `quiz_menu_tools`, `submit.rs` lockdown browser popup.
- **accounts-shell (5)**: the session-mutating params `persist_headless` and
  `headless`/`force_user` (show/take), `page without a login` (2), and the take
  POST page with session state.
- **assignments / calendar-notify (14)**: `classic_writes.rs` (grading periods,
  overrides, `all_dates`, graded type transition, SLM test-mode sync, bulk
  publish with submissions); `quizzes_api.rs` (graded transition, publish with
  questions); `edit_page.rs` (grading periods, `suppress_assignments`,
  non-standard override, query override params); and `common.rs` destroy
  guards. The common.rs guards cover assignment links, rubric associations and
  version yaml, plus paced-course content_tag destroy.
- **submissions / grading (8)**: regrades and outcome alignments in `submit.rs`
  and `score_updates.rs`; `update_scores` older attempt / submission data.
- **shell (1)**: `score_updates.rs` "quiz not assigned to student". This is
  `reject!` 403 HTML, which needs a shared RequestError page.
- **files / user_content (11)**: `questions_crud.rs` link processing and
  `translate_links` (7), `stats_reports_api.rs` CSV attachment abort (2),
  `tail_pages.rs` zip download, `submit.rs` answer links files.
- **ai / external services (16)**: `ai_experiences.rs`
  `llm_conversation_base_url configured` (8, an external LLM service), sync
  statuses (3), and context files (3). Also the `smart_search` Bedrock client
  and the 404 referer `send_broken_content` case.
- **respondus (48)**: these need soap4r/REXML parsing semantics:
  - `soap.rs` envelope, multi-ref and encoding shapes (26);
  - `context.rs` Marshal session shapes (5);
  - `respondus.rs` LDAP logins, password rehash,
    `persist_inferred_authentication_providers`, enrollment state
    recalculation, temporary invitations, replace-quiz `build_assignment` and
    settings shapes (17).

  All are in-area, but they are edge inputs the check suite never sends.
- **quizzes in-area edge cases (51)**:
  - preview/settings_only/anonymous submissions and regraded attempt versions;
  - question-bank group generation (writes quiz_questions);
  - `history_page.rs` complex types and blank-input HTML parsing;
  - legacy statistics, `question_banks` filtered/managed HTML and
    `fixup_quiz_math_questions`;
  - moderate pagination, group overrides, and edit calculated values;
  - take data shapes Canvas never writes (blank names with regex syntax,
    non-scalar ids).

## Cost

- Start `2026-12-11T10:18:03Z`. Most wall time went to the shared cargo-slot
  queue: about 1.5 h per gate build behind 13 others.
- Commits: `2372099f2e6` (code and `rust/scripts/w22-quizzes/`), plus this
  report.
