# Wave 18: sentinels-b (slot 12)

Input: the 698 sentinel and unreachable tags in `/scratch/w18-briefs/sites/sentinels-b.tsv`
(`routes/graphql/ops_modules.rs` onward). Each swap was checked against the Rails action, and
a branch was deleted as unreachable only where a proving line could be named. My seven code
commits remove a net 407 `Fallback(` sites (414 removed, 2 added in comments or strings).
Across `rust/crates`, the count is 7,803 at base `7e65e79fcae` and 7,003 at `24820b58283`,
counting every worker's commits.

## Commits

- `bc0ff32618e` gate 1 scripts (`rust/scripts/sentinels-b/`): the errors2 harness on slot
  12, case sets `lti`, `modules`, `outcomes`, `tail`, `graphql`, `graphql2`, `lti_fix`,
  `exports_fix`, a `seed_rqd.rb` that turns on restrict quantitative data, and `gate2.sh`.
  The DB dump covers only the `public` schema, because canvas_test_12's `dash_snap` schema
  (about 84 GB of rows) made `pg_dump` swap the box.
- `c02487862ee` lti, -52:
  - The external_tools show, finished and eula 401 pages keep Rack's `no-cache`, as
    ExternalToolsController sends.
  - The report_review and eula login check now runs first, as `require_user` does.
  - Link headers use `api::with_link`.
  - Missing tools in update and destroy render the context's 404.
- `27cb380dfd0` modules, -38:
  - The progressions, choose, edit_mastery_paths and URL item refusals render the
    course's 401 or 404 in the modules tab.
  - Bad `_method` values get the routing 404.
  - Deletes four web stubs that no route reached.
- `2faf9dbaef9` course pages, -54: rubrics, outcomes, pacing, pages, content exports and
  imports, and microfrontends. The content exports 401 keeps Rack's `no-cache`.
- `862b2051dcb` quizzes, -44:
  - Non-form POSTs and bad verbs get the routing 404.
  - Logged-out requests get the login answer.
  - Question bank arms are marked unreachable.
- `27c1c284432` users and registration, -52.
- `ed9edfb99cc` submissions, speedgrader, SIS and jobs, release notes, polls and smart
  search, -49. `release_notes::gate_api` now answers directly.
- `24820b58283` graphql, groups and collaborations, inbox, courses, info, k5, -119:
  - `required_variable` replaces missing-input sentinels in about 30 mutations.
  - `GetStudentAssignment`'s `hidePoints` uses the shared `restrict_quantitative_data`,
    as `RubricAssociation#hide_points(user)` does.

## Gates

- **Gate 1** (`run.sh <set>`: HTTP plus a full DB row diff, with teacher, student, outsider
  and logged-out requests):
  - lti 71/84 and modules 53/54. The remaining diffs are pre-existing: the missing-tool 302
    for teacher and student, and the student XHR progressions JSON.
  - lti_fix 7/8: the remaining one is the pre-existing student 302.
  - outcomes 42/48: the teacher 200 pages differ in where the cookie-consent script sits,
    which is pre-existing. The content exports 401 cache diff was fixed, and exports_fix
    is 1/1.
  - tail 46/51, all pre-existing:
    - `managed_quiz_data` teacher 200 cache headers.
    - `submissions#index` teacher and outsider (a 401 page vs 403 JSON).
    - A rubrics destroy error report that differs only in `X-Forwarded-For` (both proxied).
    - The profile_pictures folder bug listed below.
  - graphql 8/8, and graphql2 15/15 (on `seed_rqd.rb`): six mutations with no input, for a
    teacher and logged out, plus the student `GetStudentAssignment` with restrict
    quantitative data on, now served by Rust.
- **Gate 2** (`gate2.sh`, check-suite ids, rust and external, 41 spec files):
  - lti 146/146, quizzes 193/193, users 316/316 and grading 629/629 in both modes.
  - modules: rust 444/444. Rails alone fails one teacher example ("deletes a module item").
  - course pages: every API file passes in both modes. `wiki_pages_spec.rb:227` (infinite
    scroll) failed with Rust serving at load average 21. It passed twice on my binary at
    load average 5, and on another worker's binary, with the same request and status
    sequence. I count it as a timing flake.
  - misc: conversations, collaborations and conferences pass in both modes.
    `groups_api_spec` fails 6 examples with Rust serving. The cause is the pre-existing
    panic listed below, and they fail the same way on another worker's binary.
- **Gate 4** (`rust/scripts/gate4.sh rust/scripts/sentinels-b/mut.patch run.sh
  exports_fix`): the mutant sets `page_no_cache: false` on the content exports 401. Gate 1
  catches it (0/1, `cache-control` no-store vs Rails' no-cache), and the reverted build
  passes 1/1.
- **Write safety**: my changes add no flags and clear two (outcome_imports and
  rubrics_upload_tail Global arms are now `unreachable!`). HEAD's other flags are unchanged.

## Pre-existing bugs found

- `groups_collab/groups.rs:356` asks a Group for `manage_sis`. No Group rule defines it, so
  the policy `debug_assert` panics in gate builds and `GET /api/v1/groups/:id/users` drops
  the connection. Ruby answers false.
- `GET /profile/profile_pictures` served by Rust doesn't create the user's "my files" and
  "profile pictures" folders, which Rails creates. It also bumps `users.updated_at`, which
  Rails leaves alone.
- LTI resource_selection writes the course's `lti_context_id` before checks that can still
  fall back to Rails.

## Left, and why

- Explicit `render template: "shared/errors/404_message"` sites. They keep crumbs and skip
  the rescue page, so they need an explicit-404 helper that takes a tab:
  - epub_exports and web_zip_exports.
  - modules items_html, bulk_items_html and module_html.
  - choose_mastery_path and edit_mastery_paths.
- Controllers that set `js_env` before the 401, where the 401 page carries that env:
  - outcomes index and show, and wiki pages (`rce_js_env`, `set_js_rights`).
  - launches 932/934/936 and deep_linking 156/159. Rust also writes `lti_context_id`
    first.
- `Fallback::raised` sites, which need Rails' exact exception messages:
  - modules module_html, mastery_paths, overrides and web_writes.
  - ags_writes.
- record_errors sites.
- Owned by other workers: the ids helpers (helpers-misc), YAML (time-yaml), and the
  graphql `list_items` sites that graphql-args converted first.
- Tags whose evidence was a model validation or flag YAML, dropped per the brief:
  - block_editor.
  - ops_wave6 3202/3513.
  - UpdateDiscussionTopic fileId.
- Actions that skip `require_user`, where the shared helper's callers differ:
  - users.rs 386 (`require_session_user`).
  - profile#show 479.
  - resource_selection (deep_linking 131, resource_link 178).
- merge.rs re-reads. They sit inside the merge writes.
- Quizzes `not_found_at` sites with before-action or tab specifics, and ai_experiences show
  unauthorized (`CourseUnauthOpts` unverified).
- lti_api 302 (the course comes from a signed token), gates and asset_processor
  feature-off sites (`require_feature_enabled` raises RoutingError), and modules.rs 405
  (web_unauthorized without a known context).
- The `names_and_roles` Link fallback. It runs before any write, and the header echoes
  request params, so it can't be proven ASCII.
- ops_wave6 `graphql_exec_error` has 37 callers. Each message needs a Rails check.
- w16_notif locale: `english()` writes `browser_locale`, and graphql timing isn't modeled.
