# serializers (shared piece 3)

**Built:** crate `canvas-serializers` (`rust/crates/serializers`). It ports `user_json`, `user_display_json`, `enrollment_json` (grades included), `section_json`, `course_json` and `account_json` as pure functions over `Rows` and one request's `Policy`. `Rows::load` reads every table once per request, so no query runs per row. Permissions come from `canvas-policy`, including the Enrollment `read_grades` and CourseSection `manage_calendar` rules that the parallel policy worker added. An input the port doesn't model returns `Unported("reason")`, and the route hands that request to Rails. Row queries are in `canvas_db::serializer_rows` and `serializer_course_rows`.

**Proof routes:** `courses#users` (`routes/courses.rs`) and `sections#index` (`routes/enrollments.rs`), list forms. These are ported: `UserSearch.scope_for` with the default and username sorts, `users_visible_to` visibility levels, enrollment state and type filters, `user_ids`, `include_inactive`, `group_ids`, differentiation tags, the fake-student filter, folio's Link header with no total, `require_user`, `set_locale` (English only), and sorting by the root ICU collation. Fallbacks, each named: search_term, enrollment_role(_id), section_ids, user_id, user_uuids, other sorts, `limit`, a non-English locale, a token request on page 1 (`log_api_asset_access` writes `asset_user_accesses`), `hide_sections_on_course_users_page`, grading periods, gravatar avatars, `score_to_grade` with a grading standard, and the section `search_term`.

## Gates
1. **Differential** (`rust/scripts/serializers/run.sh`, slot 4). It seeds the policy world plus serializer variety, records Ruby JSON, and Rust compares bytes. There are 1897 cases. 1641 match and 0 differ. 256 are Unported: grading periods 114, `user_json sections` 93, `registration_settings` 15, gravatar 13, course tabs 10, grading-standard grades 7, fake student 4. With rows tampered after loading, 182 of 182 cases fail. Byte matching also covers key order, string ids and HTML-entity escaping.
2. **HTTP parity** (`rust/scripts/serializers/http_diff.py`). 2431 of 2431 responses are identical: status, Link, cache headers, ETag presence and body bytes. The requests are 11 users shapes and 6 sections shapes, in every course, for enrolled, admin, outsider, deleted and anonymous viewers, with and without string ids.
3. **Check suite** (`both-modes.sh` SLOT=4). sections_api 79, courses_api 427, people 75, people_settings 20 and gradebook 54. Rust mode: 655 of 655 pass. Rails only: 655 of 655 pass. This is a sample. 155 check-suite files (3875 examples) touch these routes, and running them all would take hours.
4. **Served by Rust** during gate 3: users 87 served by Rust and 60 proxied, sections 1 and 15. Top reasons: grading-standard grades 52, token page 1 4, `for_user_in_context` 3. The other sections requests were writes.
5. **Negative control:** with the roster order reversed, `people_spec.rb:242` failed. After the revert, 75 of 75 pass. Reversing the section order broke nothing in sections_api_spec, because that spec sends only one session GET.

## Cost
| | |
|---|---|
| Start / end (UTC) | 2026-11-23 15:23 / 16:46 |
| Rust lines added | about 3300 (crate 1900 with course and account, db rows 650, routes 560, test 300), plus 500 of Ruby, Python and shell harness |
| Commits | d8e4b899708, 2c3dab25f55, f35ef4744f0, a6d5df32eee, 4b8bf16f6ca, 5041781b492, 554af2b57e0, plus registration commits |
| Shared-layer changes | none. Two lines in `web/Cargo.toml` and `routes/mod.rs`, added via register-line |
| Blocked / slowed | HEAD's `eportfolios.rs` does not compile (it reads the removed `Call.json`). I patched it locally in my build worktree only. The shared checkout had other workers' broken code, so I built in detached worktrees. |
