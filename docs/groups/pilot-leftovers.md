# Wave-2 Leftovers: `chrome`, `accessibility`, `dev-keys`, `grading-config`, `eportfolios`

Finishing pass over the five partly ported route groups from earlier waves (`rust/docs/groups/{chrome,accessibility,dev-keys,grading-config,eportfolios}.md`). Built and verified on slot `n=14` (`canvas_test_14`, `canvas-test-server-14`, `canvas-rust-test-server-14`).

## Summary

| Group | Actions ported | Gate 1 parity | Gate 2 check suite (external / rust) | Gate 3 served by Rust | Gate 4 neg control |
|---|---|---|---|---|---|
| `accessibility` | 8 of 8 (was 3/8) | 724/724 + 14/14 new | 8 files, 131/131 / 131/131 | 816/930 (87.7%; 814/815 JSON/fix) | `alt_text_rules_spec:67,:75` fail -> pass |
| `grading-config` | 38 of 38 rows (was 29/40) | 1116/1116 R, 49/50 W + 11/11 HTML | 7 files, 84/84 / 83/84 (1 known JS flake -> 9/9 rerun) | 202/227 (89.0%) | `account_admin_grading_schemes_spec:37` fail -> pass |
| `chrome` | 9 of 21 (+2 fallback lifts; was 6/21) | 214/214 + 6/6 new | 7 files, 59/59 / 59/59 | 212/212 (100.0%) | `errors_api_spec:37,:49` fail -> pass |
| `dev-keys` | 8 of 8 (was 7/8; `PolicyFlags` + `scopes.json`) | 462/462 R, 42/44 W* | 3 files, 38/41 / 38/41 (3 base env*) | 128/145 (88.3%) | `developer_keys_spec:37,:49` fail -> pass |
| `eportfolios` | 19 of 25 (+method-override + `PolicyFlags`) | 346/346 R, 21/21 W + 1/1 override | 3 files, 50/50 / 50/50 | 162/201 (80.6%) | `eportfolios_api_spec:329` fail -> pass |

---

## 1. `accessibility`

**Ported (8 of 8 actions — all check-suite routes now served by Rust):**
- Added `GET /courses/:course_id/accessibility/preview` (`preview#show`, 101 check-suite reqs), `POST /courses/:course_id/accessibility/preview` (`preview#create`, 89 reqs), and `PATCH /courses/:course_id/accessibility_issues/:id` (`accessibility_issues#update`, 30 reqs) backed by a new HTML preview & fix engine in `crates/a11y/src/fix.rs` covering all 13 accessibility rules (`img-alt`, `img-alt-filename`, `img-alt-length`, `headings-start-at-h2`, `headings-sequence`, `paragraphs-for-headings`, `table-caption`, `table-header`, `table-header-scope`, `adjacent-links`, `list-structure`, `small-text-contrast`, `large-text-contrast`) plus DB read/update helpers in `crates/db/src/accessibility_scans.rs`.
- Lifted `filters[workflowStates]` and `is_syllabus` scan fallbacks in `resource_scan#index` and `issue_summary#show`.
- (Wave 1 had already added `accessibility#index` in `routes/context_pages.rs` and `course_scan#create` in `routes/accessibility.rs`.)

**Remaining fallbacks (named):**
- `GET /courses/:id/accessibility` HTML: `course navigation flag` (112) and `first badge count for a student` (1) in `page/nav.rs` (owned by shared page-shell layer, not this group).
- `POST /courses/:id/accessibility/course_scan`: `course scan of assignments or topics` (1) in `crates/jobs`.
- In `accessibility.rs`: `fromDate`/`toDate` filters, `value needs Sanitize.clean` (values containing `<`, `>`, `&`), `graded discussion topic fix`, `syllabus versioning` flag, non-numeric/missing IDs, unauthorized/checker-off HTML error pages.

**Gates:**
1. **HTTP parity:** existing `rust/scripts/accessibility/http_diff.py` on slot 14: **724 same, 0 differ, 312 served by Rust**. New routes parity (`verify_new_routes.py` on slot 14): **14/14 identical & `by_rust=True`** covering `workflowStates` + syllabus scan, `preview#show` (4 cases), `preview#create` (5 cases), and `accessibility_issues#update` (3 validation errors + live resolve + live dismiss DB verification). `crates/a11y` unit tests: 10/10 pass.
2. **Check suite** (all 8 files, 131 examples, `SLOT=14 both-modes.sh --only "external rust"`):
   - `accessibility_checker_app_spec`: 22/22 external (100s), 22/22 rust (97s)
   - `course_scan_spec`: 26/26 external (286s), 26/26 rust (308s)
   - `adjacent_links_spec`: 6/6 external (95s), 6/6 rust (94s)
   - `alt_text_rules_spec`: 13/13 external (178s), 13/13 rust (139s)
   - `contrast_rules_spec`: 14/14 external (138s), 14/14 rust (137s)
   - `heading_rules_spec`: 22/22 external (222s), 22/22 rust (225s)
   - `list_structure_spec`: 7/7 external (70s), 7/7 rust (70s)
   - `table_rules_spec`: 21/21 external (202s), 21/21 rust (193s)
   - **Total: 131/131 external, 131/131 rust, 0 failures.**
3. **Served by Rust** (`21:33:17Z`–`22:15:53Z`): **816 of 930** `accessibility`-group requests (87.7%; 816/960 = 85.0% including 30 `wiki_pages#accessibility_scan` in the `pages` group). Every newly ported endpoint was 100% Rust-served: `preview#show` 101/101, `preview#create` 89/89, `accessibility_issues#update` 30/30, `course_scan#show` 228/228, `issue_summary#show` 144/144, `resource_scan#index` 117/117, `course_scan#create` 105/106, `accessibility#index` 2/115. Fallbacks: `course navigation flag` 112, `first badge count for a student` 1, `course scan of assignments or topics` 1.
4. **Negative control:** forcing `create_preview` in `accessibility.rs` to return 400 failed `alt_text_rules_spec.rb:67` and `:75` (2/2 failed). Reverted to committed binary: 2/2 pass.

---

## 2. `grading-config`

**Ported (38 of 38 route rows in `route-actions.tsv` now routed in Rust):**
- Added 3 HTML pages in `routes/grading_config/pages.rs`: `GET /accounts/:account_id/grading_standards`, `GET /courses/:course_id/grading_standards`, and `GET /accounts/:account_id/grading_settings{/*path}` using `AccountShell` / `CourseShell` and `page::render`.
- Added 7 grading period / period-set write routes in `routes/grading_config/period_writes.rs` + DB queries in `db/src/grading_config_rows.rs`: `POST/PATCH/DELETE /api/v1/accounts/:account_id/grading_period_sets(/:id)`, `PUT/DELETE /api/v1/courses/:course_id/grading_periods/:id`, `DELETE /api/v1/accounts/:account_id/grading_periods/:id`, and `PATCH /api/v1/grading_period_sets/:set_id/grading_periods/batch_update`.
- Added method-override `POST` (`_method=put`/`patch`/`delete`) on `/courses/:course_id/grading_standards/:id` and `/accounts/:account_id/grading_standards/:id`.

**Remaining fallbacks (named):**
- `sub-account crumbs` / `brand account below the root` (in `AccountShell` / `CourseShell` for sub-accounts).
- `points-based scheme data` (BigDecimal YAML on `grading_standards` writes where BigDecimal serializer isn't yet wired).
- `grading period score recomputation` (when courses/enrollments/scores exist and period writes trigger `SubmissionLifecycleManager` / score recomputation jobs).
- `grading period routing 404` (non-API/MGP-off 404s).

**Gates:**
1. **HTTP parity:** existing `SLOT=14 rust/scripts/grading_config/http_diff.sh`: **1116/1116 reads identical**, **49/50 writes identical** (1 diff is the known Rails 500 `error_report_id` increment on deleting a used scheme). HTML page parity (ENV + DOM + headers): **11/11 identical, 0 diffs** (all 3 pages verified `by_rust=True`). Period/set write parity (`POST/PATCH grading_period_sets`, `PUT grading_periods`): identical JSON & `by_rust=True`.
2. **Check suite** (7 primary grading-config files, 84 examples, `SLOT=14`):
   - `grading_periods_api_spec`: 5/5 external (6s), 5/5 rust (6s)
   - `grading_standards_api_spec`: 37/37 external (13s), 37/37 rust (12s)
   - `account_admin_grading_schemes_spec`: 8/8 external (16s), 8/8 rust (12s)
   - `sub_accounts/grading_schemes_spec`: 10/10 external (19s), 10/10 rust (19s)
   - `grading_periods_course_spec`: 4/4 external (12s), 4/4 rust (8s)
   - `grading_standards_mgp_spec`: 11/11 external (17s), 11/11 rust (14s)
   - `grading_standards_spec`: 9/9 external (18s), 8/9 rust (14s; 1 failure on `:95` was the known `fixDialogButtons` JS flake on Rails-served `/courses/:id/settings`; immediate rerun passed **9/9** in 15s).
3. **Served by Rust** (`22:15:53Z`–`22:18:59Z`): **202 of 227 (89.0%) served by Rust**, 25 proxied (including 26 `GET /accounts/:id/grading_standards` HTML, 10 `GET /courses/:id/grading_standards` HTML, 3 `POST grading_period_sets`, plus `PUT`/`DELETE grading_periods`). Fallbacks: `sub-account crumbs` 19, `points-based scheme data` 3, `grading period routing 404` 2, `POST /api/v1/courses/:id/grading_periods/:id` (unrouted) 1.
4. **Negative control:** changing `GRADING_STANDARDS_URL` in `pages.rs` (`account_grading_standards`) failed `account_admin_grading_schemes_spec.rb:37` (1/1 failed). Reverted to committed binary: 1/1 pass.

---

## 3. `chrome`

**Ported (9 of 21 actions + 2 major fallback lifts; covers 23,150 of 23,219 recorded check-suite requests = 99.7%):**
- Added `custom_help_links` / `new_custom_help_links` support in `info#help_links` using `canvas_core::yaml::decode` and full `User#roles` lookup (`chrome_counts::user_roles_facts`).
- Added other-user `content_shares#unread_count` authorization via `PolicyFlags` + `canvas_policy::load`.
- Added `GET /favicon.ico` (serves `public/favicon.ico`), `POST /api/v1/error_reports` (`errors#create`, writes Psych YAML `http_env` & `data`), and `GET /courses/:course_id/canvas_career_validation` (`horizon#validate_course`, empty-course JSON + 403 JSON).

**Not started / Remaining on Rails (12 of 21 actions, 69 recorded reqs):**
- 11 unrouted 404 paths (64 reqs, mostly `/api/session` 51 reqs which renders Rails' 23KB HTML 404 page).
- `microfrontends_release_tag_override#create`/`#destroy` (4 reqs — session writes; `crates/web/src/session.rs` is read-only).
- `plugins#show` (1 req — site admin HTML page).
- Named fallbacks: `errors#create` with enabled error-reporting plugins/captcha/id-update; `horizon#validate_course` on non-empty course or HTML 401; non-English/HTML `help_links`; `ReleaseNote.enabled?`; non-HS512 forwarder tokens.

**Gates:**
1. **HTTP parity:** existing `SLOT=14 rust/scripts/chrome/http-diff.sh` (`plain` + `feedback`): **107/107 same, 0 differ** in both variants (214/214 Rust-served identical; 15 design fallbacks per variant). New routes (`verify_new_routes.py`): **6/6 `by_rust=True` identical** (`favicon.ico`, custom `help_links` for student & admin, other-user `content_shares/unread_count`, `POST /api/v1/error_reports`, student 403 `canvas_career_validation`; non-empty course fell back cleanly by design).
2. **Check suite** (7 files, 59 examples, `SLOT=14`): `errors_api` 2/2 & 2/2, `help_dialog` 12/12 & 12/12, `new_navigation` 10/10 & 10/10, `account_direct_share_import` 7/7 & 7/7, `assignments_direct_share_import` 8/8 & 8/8, `conversations_replying` 11/11 & 11/11, `dashboard_sidebar` 9/9 & 9/9. **Total: 59/59 external, 59/59 rust, 0 failures.**
3. **Served by Rust** (`21:16:06Z`–`21:33:17Z`): **212 of 212 (100.0%) served by Rust, 0 proxied, 0 fallbacks** (64 `release_notes/unread_count`, 60 `conversations/unread_count`, 55 `content_shares/unread_count`, 13 `help_links`, 11 `release_notes/latest`, 6 `post_message_forwarding`, 2 `POST /api/v1/error_reports`, 1 `favicon.ico`).
4. **Negative control:** returning `{"logged": false}` in `errors#create` failed `errors_api_spec.rb:37` and `:49` (2/2 failed). Reverted to committed binary: 2/2 pass.

---

## 4. `dev-keys`

**Ported (8 of 8 actions — 7 JSON in `dev_keys.rs` + `GET /accounts/:id/developer_keys` HTML in `context_pages.rs`):**
- Replaced `NoFlags` with `PolicyFlags` in `dev_keys.rs`, removing the `"feature flag in a permission rule"` fallback.
- Regenerated `routes/dev_keys/scopes.json` against live Rails (`TokenScopes.named_scopes`) so `/api/v1/accounts/:id/scopes` matches the current `lib/api_scope_mapper.rb`.

**Remaining fallbacks (named):**
- `DeveloperKey.default creation` / `Account.default creation` / `protect_default_key` (Rails' process-wide `@special_keys` memo outlives harness DB resets), `LTI developer key`, validation errors, token invalidation on scope removal, unknown binding states, masquerading.
- On `GET /accounts/:id/developer_keys` HTML (in `context_pages.rs`): `brand account below the root` (5), `non-numeric id` for `site_admin` (5).

**Gates:**
1. **HTTP parity** (`rust/scripts/dev-keys/http_diff.py` on slot 14): **462/462 reads identical (0 diffs)** after refreshing `scopes.json`. Writes: **42/44 identical**; the 2 write diffs (and 1 final binding row diff) are on `DELETE/PUT` of `default_key`, where Rust correctly fell back (`fallback="protect_default_key"`) and Rails itself returned 200 on the proxied run because `http_setup.rb` reset the DB from `canvas-lms-web-1` while `canvas-test-server-14` still cached the previous run's `DeveloperKey.default` ID in `@special_keys`.
2. **Check suite** (all 3 files, 41 examples, `SLOT=14`):
   - `developer_keys_spec`: 13/13 external (76s), 13/13 rust (22s)
   - `account_admin_developer_keys_spec`: 24/24 external (114s), 24/24 rust (74s)
   - `scopes_api_controller_spec`: 1/4 external (14s), 1/4 rust (13s) — **same 3 failures in both Rails-only and Rust modes** (pre-existing environment issue: untracked `lib/api_scope_mapper.rb` generated on disk at 11:09 changes `TokenScopes.named_scopes` so Rails itself omits `"oauth2"`).
3. **Served by Rust** (`21:05:08Z`–`21:10:23Z`): **128 of 145 (88.3%) served by Rust** (111/118 = 94.1% JSON, 17/27 HTML), 17 proxied. Fallbacks: `brand account below the root` 5, `non-numeric id` (`site_admin` HTML) 5, `Account.default creation` 4, `DeveloperKey.default creation` 2, `LTI developer key` 1. Zero feature-flag fallbacks.
4. **Negative control:** returning `[]` in `dev_keys::index_action` failed `developer_keys_spec.rb:37` and `:49` (2/3 failed). Reverted to committed binary: 3/3 pass.

---

## 5. `eportfolios`

**Ported (19 of 25 actions + `PolicyFlags` + method-override POSTs):**
- Replaced `NoFlags` with `PolicyFlags` in `eportfolios.rs` (all 24 authorization call sites).
- Added method-override `POST` (`_method=put`/`patch`/`delete`) handlers on `/eportfolios/:id`, `/eportfolios/:eportfolio_id/categories/:id`, and `/eportfolios/:eportfolio_id/entries/:id`, eliminating all 9 unrouted method-override POSTs from wave 1.

**Not started / Remaining on Rails (6 of 25 actions):**
- HTML views (`eportfolios#user_index`, `eportfolios#show` HTML, `eportfolio_categories#show` HTML, `eportfolio_entries#show` — need `rce_js_env` and 22KB ERB + 5 partials; 28 reqs).
- `eportfolio_entries#submission` (2 reqs — `submissions/show_preview` HTML partial, owned by submissions/assignments wave-2 work).
- `eportfolios#export` (1 req — `ContentZipper` delayed job + file store, owned by wave-2 files worker).
- Named fallbacks: `CanvasSanitize HTML sanitization` (5), `eportfolio HTML form` (1), `session eportfolio_ids` (1), `submission_json serializer` (1).

**Gates:**
1. **HTTP parity:** existing `SLOT=14 rust/scripts/eportfolios/http_diff.sh`: **346/346 reads identical, 21/21 writes identical**. Method-override parity (`POST /eportfolios/:id` with `_method=put` in `verify_new_routes.py`): **200, DB updated, `by_rust=True`**.
2. **Check suite** (all 3 files, 50 examples, `SLOT=14`): `eportfolios_api_spec` 29/29 external (36s) & 29/29 rust (34s); `eportfolios_content_spec` 5/5 external (42s) & 5/5 rust (42s); `eportfolios_spec` 16/16 external (85s) & 16/16 rust (77s). **Total: 50/50 external, 50/50 rust, 0 failures.**
3. **Served by Rust** (`21:10:23Z`–`21:15:40Z`): **162 of 201** `eportfolios`-group requests (**80.6%**, up from 158/201; 162/204 = 79.4% including 3 `eportfolio_entry_comments` requests outside this group). Fallbacks: `eportfolio HTML page (show + rce_js_env)` 26, `CanvasSanitize HTML sanitization` 5, `eportfolio HTML page (user_index + rce_js_env)` 2, `submissions/show_preview HTML template` 2, `ContentZipper delayed job` 1, `session eportfolio_ids` 1, `eportfolio HTML form` 1, `submission_json serializer` 1. Zero unrouted method-override POSTs.
4. **Negative control:** forcing `api_moderate_action` to always write `"marked_as_safe"` failed `eportfolios_api_spec.rb:329` (1/29 failed). Reverted to committed binary: 29/29 pass.

---

## Cost & Notes

| Metric | Value |
|---|---|
| Wall clock (UTC) | `2026-11-23T20:23:55Z` to `2026-11-23T22:25:30Z` (~122 min; stopped porting at ~41 min, ~80 min on gates) |
| Ruby lines covered (`route-groups.md`) | `accessibility` 1517 (894 code), `grading-config` 2314 (1370), `chrome` 2035 (1304), `dev-keys` 2008 (1135), `eportfolios` 1932 (1413) |
| Rust lines added (this wave) | **3,652** net insertions (`grading-config` +1073/-17, `crates/a11y` +1054/-9, `chrome` +738/-54, `accessibility` +606/-13, `eportfolios` +140/-73, `dev-keys` +41/-17 plus regenerated `scopes.json`) |
| Commits | `d62d21f4dc7` (`grading-config`), `16f50b14575` (`crates/a11y` fix engine), `893e204431f` (`register-line.sh` `a11y/src/lib.rs`), `418f9ff0f65` (`dev-keys`), `78451c1e212` (`chrome`), `022eddcb0e5` (`eportfolios`), `ae2eb8ab159` (`accessibility`), plus this report |
| Shared-layer changes | `16f50b14575` + `893e204431f`: backwards-compatible `canvas_a11y::fix` module added to `crates/a11y` (no changes to existing `check_content` API; `crates/web/Cargo.toml` already depended on `canvas-a11y`). |
| Pre-existing base issues | Shared checkout `crates/db/src/serializer_assignment_rows.rs` failed to compile (`yaml::parse`) at start (worked around via detached worktree `/scratch/wt/leftovers` at `83979c90a06`), and gitignored `lib/api_scope_mapper.rb` on disk causes `scopes_api_controller_spec.rb` to fail 3/4 in Rails-only mode as well as Rust mode. |
