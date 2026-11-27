# Wave 11: page-shell (slot 3)

2026-11-27, 08:53 to 11:18 UTC.

## Done
Total landed on `rust-port`: **~165 cp10 requests** across 5 commits (+470 / -51 Rust lines; +574 Gate 1 script lines), plus **~71 cp10 requests** fully verified (Gates 1–4) and archived in `/scratch/wave11-leftovers/page-shell/` pending concurrent `page/{mod,shell,env,layout}.rs` commits.

1. **`POST /api/v1/jwts/refresh` (unregistered)** (51 cp10 reqs) — `066d1896ad3`
   - Ported invalid/missing JWT handling in `routes/chrome.rs` (401 unauthenticated, 400 missing/empty/malformed JWT, 400 Ruby-base64 decode failure, 5-part encrypted JWT fallback to Rails).
   - Gate 1 (`rust/scripts/page-shell/jwts_refresh_diff.py`): 9/9 identical, 0 differ (8/9 `served="rust"`, 1/9 five-part fallback).
   - Gate 2 (`block_content_editor_spec.rb`, 42 check-suite examples): external 42/42, rust 42/42 (0 failures).
   - Gate 3: 43/43 `/api/v1/jwts/refresh` `served="rust"`, 0 fallbacks.
   - Gate 4 (negative control): broke `"required"` -> `"gate4_broken_required"` -> `jwts_refresh_diff.py` failed 6/9 (3 differ, exit 1), then reverted.

2. **`LTI tools` (`module_menu`, `module_menu_modal`, `module_index_menu_modal`, `submission_type_selection`)** (~31 of 63 cp10 reqs) — `19a932e076f`
   - Shared files: `rust/crates/web/src/page/{rce.rs,context.rs}` (backwards-compatible).
   - Added the 4 placements to `SUPPORTED_TOOL_PLACEMENTS` (skipping LTI 1.3 `tool_id` tools so they keep falling back) and enabled `context.rs` external-tool visibility check.
   - Gate 1 (`rust/scripts/page-shell/lti_tools_w11_diff.py`): 7/7 identical, 0 differ (5/5 200 pages `served="rust"`, 2/2 refused 401 proxied).
   - Gate 2 (`context_modules_menu_tools_spec.rb`, `context_modules_external_tools_spec.rb`, `assignments_external_tool_spec.rb`, 37 check-suite examples): external 37/37, rust 37/37 (0 failures).
   - Gate 3: `served="rust": 255`, `served="proxy": 28`, `fallback="LTI tools"` dropped from 31 to 2 (remaining 2 are LTI 1.3 `tool_id` tools).

3. **`Account.default creation` (23) + `DeveloperKey.default creation` (21)** (44 cp10 reqs) — `5f83e35ffde`
   - Shared files: `rust/crates/db/src/{accounts.rs,developer_keys.rs}`, `rust/crates/web/src/ctx.rs` (backwards-compatible).
   - Ported idempotent default-root Account creation (with default `EnrollmentTerm` and `RoleOverride`s) and `DeveloperKey.default` creation on demand across `ctx.rs`, `routes/auth/tokens.rs`, and `routes/dev_keys.rs`.
   - Gate 1 (`rust/scripts/page-shell/default_creation_diff.py`): 5/5 identical, 0 differ, 5/5 `served="rust"`.
   - Gate 2 (7 spec files, 137 check-suite examples): external 137/137, rust 137/137 (0 failures).
   - Gate 3: `served="rust": 396`, `served="proxy": 104`, `Account.default creation`: 0, `DeveloperKey.default creation`: 0.

4. **`CSRF token`** (15 cp10 reqs) — `7ceb0021c0f`
   - Shared file: `rust/crates/web/src/api/mod.rs` (backwards-compatible `serve_json_no_csrf` + 422 JSON `{"errors":[{"message":"An error occurred.","error_code":"unprocessable_content"}]}` on bad CSRF for `/api/*`).
   - Wired `quizzes#backup`, `quizzes#record_answer`, and `external_content#selection_test` to `serve_json_no_csrf` matching Rails `protect_from_forgery except:`.
   - Gate 1 (`rust/scripts/page-shell/csrf_diff.py`): 5/5 identical, 0 differ, 5/5 `served="rust"`.
   - Gate 2 (combined T4–T7 check-suite run, 122 examples): external 122/122, rust 122/122 (after re-running 1 transient `Account.default` setup race on `calendar2_general_spec.rb:319`, which passed in 2.57s).
   - Gate 3: `served="rust": 937`, `served="proxy": 61`, `CSRF token`: 0.

5. **`course state or root`** (24 of 36 cp10 reqs) — `963b9fdb42e`
   - Opted `content_migrations#index` (9), `quizzes#edit` (8), `quizzes#show` / `submission_versions` / `submission_events_log` (5), and `courses#copy` (2) into `CourseShell::load_any_root` (`quizzes#index` left for slot 12).
   - Gate 1 (`rust/scripts/page-shell/course_any_root_diff.py`): 7/7 identical, 0 differ (`migrations_teacher`, `quizzes_index_teacher`, `quizzes_show_teacher`, `quizzes_edit_teacher` `served="rust"`; refused student/outsider 401 identical; pre-existing single-root `deferredBundles`, `padless-content`, and `quizzes#edit` `SUBMISSION_DOWNLOAD_DIALOG_TITLE`/`new_math_equation_handling` diffs noted).
   - Gate 2 & 3 (combined 122-example run): 122/122 pass; `course state or root`: 1 (on `courses#settings`, owned by slot 9), 0 on our 4 handlers.

## Verified Leftovers (`/scratch/wave11-leftovers/page-shell/`)
Both patches below passed Gate 1, Gate 2 (122/122), and Gate 3 (`unauth_flash=0`, `flash_write=0`, `user_tz=0`), and were archived instead of committed because concurrent `GroupShell` / `users-accounts` / `page-k5` commits modified `page/{mod,shell,env,layout}.rs` in the shared checkout during wrap-up:
- **`target4-unauth-flash/`** — `unauthorized with flash` (17) + `flash with a session write` (5) = **22 cp10 reqs**. Gate 1 (`unauthorized_flash_diff.py`): 5/5 identical, 6/6 `served="rust"`.
- **`target6-user-tz/`** — `user locale, time zone or pronouns` (**~49 of 56 cp10 reqs**: `/calendar`, `/calendar2`, `calendar_events/{new,edit}`). Gate 1 (`user_tz_pronouns_diff.py`): 12/12 identical. Gate 4 (negative control): breaking `calendars_show_page` to HTTP 500 failed `spec/selenium/calendar/calendar2_general_spec.rb[1:1:1]` (1 example, 1 failure, `served="rust" path="/calendar2" status=500`), then reverted.
- **`masquerade_diff.py`** — ready Gate 1 parity script + implementation checklist for `masquerading` (22) and `masquerade permission check` (13) (not yet implemented).

## Remaining Targets (Wave 12)
- Land verified leftovers `target4-unauth-flash/` (22) and `target6-user-tz/` (~49).
- `masquerading` (22) + `masquerade permission check` (13) = 35 cp10 reqs.
- `LTI tools` (~32 remaining of 63): `course_home_sub_navigation`, `file_menu`, `global_navigation`, LTI 1.3 `tool_id` tools.
- `page without a login` (22): anonymous login redirects and public course/catalog HTML.
- `course state or root` (~12 remaining of 36): `courses#show`, `courses#settings`, `quizzes#index`, `assignments#new`, `courses#users`, `link_validator`.

## Security
- All 5 Gate 1 scripts include unauthenticated or unauthorized refusal cases; refusals match Rails (401/400 or proxied).
- `CourseShell::load_any_root` scopes policy evaluation to the course's own root account and leaves domain-root admins with no elevated rights on foreign roots.
- `serve_json_no_csrf` is opt-in and applied only to actions whose Rails controllers explicitly `skip_before_action :verify_authenticity_token` / `protect_from_forgery except:`.
- `user.pronouns` stays guarded behind `can_add_pronouns` in `target6-user-tz/` so pages with custom user serializers (e.g. `OBSERVER_OPTIONS`) never diverge.
