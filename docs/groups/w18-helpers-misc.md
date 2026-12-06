# w18 helpers-misc

Slot 10. 2026-12-05/06. Log: /scratch/wave18-leftovers/helpers-misc/LOG.md.

`Fallback(` in rust/crates: 7,803 at 7e65e79fcae, 7,742 after (-61,
counting the few narrower fallbacks added below).

## What changed
- `5c600a72671` scripts: `rust/scripts/helpers-misc/` holds the gate 1
  runner, diff (adds Bearer tokens and UUID/JWT masks), seeds and cases
  (sets `deleted`, `gp_create`, `gp_groups`, `url`), `gate2.sh`, and the
  Ruby URL corpus `url_expected.json`.
- `41a7169c537` assignments (grading-periods-check):
  `assignments/grading_periods.rs` ports
  `SubmittablesGradingPeriodProtection` for assignment create and the
  assignment group checks.
  - API create refuses a due date in a closed period with Rails' 403.
    The response reports `in_closed_grading_period: false` for
    non-members, as Rails memoizes it before the save.
    `only_visible_to_overrides` still falls back: its save writes
    grading period scores that Rust's create path doesn't.
  - Group API update (weight/rules), API and web destroy refuse a group
    with an assignment in a closed period; reorder across groups gives
    Rails' 401 message.
  - The web create and web group update fallbacks are gone: Rails' web
    actions have no such check.
- `c18f3e2e7c3` api (deleted-course-with-token, from-unported-fallback):
  `api::find::deleted_course` falls back only for InstAccess, the one
  source that sets `@token` in `get_context`; every other request gets
  the 404 Rust already rendered. 12 call sites. A deleted group is
  always a 404 (`Group.active`). 38 `map_err(|Unported(why)| ...)` became
  `map_err(Fallback::from)`.
- `ac5179c1948` modules (module-item-url-validation): `web/src/ruby_uri.rs`
  ports `CanvasHttp.validate_url` over Ruby's `RFC3986_Parser#split`
  (79/79 corpus cases, 7,000/7,000 fuzz cases against Ruby). Module item
  API create/update and web add/update answer bad URLs with Rails' 400
  and save the normalized URL. Non-ASCII URLs, a bad URL at an explicit
  position, and a bad URL with module_id/published in an update still
  fall back.

## Gates
- Gate 1 (slot 10): deleted 101/106 (the 5 diffs are logged-out and
  page-disabled paths these changes don't touch); gp_create 22/22 bodies;
  gp_groups: every refusal matches. url 51/52.
- The remaining gp_groups and url diffs also appear on a course with no
  grading periods (`gp_seed_nogp.rb`), so they predate this work. Most
  come from the harness's browser-like Accept header, which makes Rails
  answer HTML where Rust answers JSON.
- Gate 2, external and rust, 13 files, 950 examples, 0 failures both
  ways: context_module_items_api, context_modules_api, pages_api,
  wiki_pages_api, assignment_groups_api, feature_flags_api,
  outcome_results_api, eportfolios_api, sis_imports_api,
  discussion_topics_api, selenium assignments_multiple_grading_periods,
  assignments_group, context_modules_teacher.
- Gate 4: allowing any URL scheme in `ruby_uri::allowed` turned 9 url
  cases into diffs.

## Found, not fixed (pre-existing, outside this family)
- Rust writes versions into the parent `versions` table; Rails writes
  the `versions_0` partition (`assignment_versions.rs`). Reads still
  see them through inheritance.
- Group API update/reorder: Rust queues `recompute_student_scores`
  where Rails recomputes inline and queues a
  `refresh_content_participation_counts` progress.
- Web assignment create doesn't create submissions or post_policies
  inline as Rails does.

## Left
- grading-periods-check: assignment update (needs
  `update_grading_period_grades`), assignments show/edit/syllabus pages,
  learning_object_dates, quizzes.
- redis-command-error: LTI files, needs mid-request fault injection.
- broadcast-notifications: needs notify_store plans.
- root-account-settings: shared `page/shell.rs`.
- section-limited-visibility, account-shell-site-admin,
  slm-module-overrides-recompute, ldap config,
  built-in-role-find-or-create, course-paces-module-sync,
  enrollment-state-recompute and the smaller patterns: not started.
