# Route group `enrollments`

**Ported (39 of 41):** `sections` (`#index` API + `.json` preserving Wave 1 parity plus `search_term`/`include[]=students`, `#show` course & unscoped, `#user_count`, `#create`/`#update`/`#destroy`/`#crosslist`/`#uncrosslist` API & web JSON, `#crosslist_check`), `terms`/`terms_api` (`#index` API JSON, `#show`, `#create`/`#update`/`#destroy` API & web JSON), `enrollments_api` (`#index` course/section/user with bookmark pagination & `Link` headers, `#show`, `#create` course & section, `#destroy`, `#accept`, `#reject`, `#reactivate`, `#show_temporary_enrollment_status`, `#bulk_temporary_enrollment_status`, `#bulk_enrollment` validation/auth), and `temporary_enrollment_pairings_api` (`#show`, `#create`).
**Not ported (2 of 41):** `GET /courses/:course_id/sections/:id` (`sections#show` HTML, 36 reqs) and `GET /accounts/:account_id/terms` (`terms_api#index` HTML, 12 reqs) — both require shared course/account nav and React layouts.
**Fallbacks (named):** HTML pages, `Enrollment::BulkUpdate` delayed job, `create_self_enrollment`, `final grade override`, `enrollments grading_period_id`, temporary enrollment index filters / `display_state` / destroy, `enroll_user` creating `default_section`, crosslist/uncrosslist with enrollments/assignments/cross-account associations or restoring deleted courses, `crosslist_check` `allowed=true` (full AR JSON), `enrollment_json` `group_ids`/`uuid`/`temporary_enrollment_providers`, user enrollments `include[]=observed_users`, non-English locales, `pagination_override_key_list`, non-API unauthenticated/token requests.

## Gates
1. **HTTP parity** (`rust/scripts/enrollments/http_diff.sh`, slot 13): 526/526 reads (with ETag/304, bookmark page 2, string IDs), 27/27 write-errors, and 21/21 mutating writes + final DB tables (`course_sections`, `enrollment_terms` + overrides, `enrollments`, `temporary_enrollment_pairings`) identical (0 diffs). Allowed differences: timestamps, sequence IDs normalized per kind, and Rails' `ApplicationController` `last_activity_at` touch on writes. Rust served 569/575 requests (99.0%; 6 named fallbacks). Wave 1 `rust/scripts/serializers/http_diff.py`: 0 diffs on `/sections` (2,465/2,467 total; 2 `courses#users` diffs from Rails' `last_activity_at` touch).
2. **Check suite** (all 10 files, 393 check-suite examples, `external` vs `rust` in one session on slot 13): `enrollments_api_spec` 221/221 & 221/221, `sections_api_spec` 79/79 & 79/79, `terms_api_spec` 47/47 & 47/47 (APIs: 347/347 both; Rust 219s vs Rails 361s), `course_sections_spec` 19/19 & 19/19 (1 locale flake on `:140` passed 19/19 on rerun), `account_admin_terms_spec` 7/7 & 7/7, `accounts_spec` 6/6 & 6/6, `cross_listing_spec` 5/5 & 5/5, `temporary_enrollment_spec` 5/5 & 5/5, `sections_teacher_spec` 3/3 & 3/3, `canvadoc_spec` 1/1 & 1/1. Zero examples fail in either mode.
3. **Served by Rust** during Gate 2: 395 of 543 `enrollments` requests (72.7% total; 395 of 495 JSON/API = 79.8%). Top fallbacks: `sections#show HTML page` 36, `final grade override` 16, `terms_api#index HTML page` 12, `temporary enrollment index filters` 12, `create_self_enrollment` 10, `enrollments grading_period_id` 8, `Enrollment::BulkUpdate delayed job` 7, `enroll_user creating default_section` 6.
4. **Negative control:** returning empty `enrollment_terms: []` in `terms#api_index` failed 16 of 47 examples in `terms_api_spec.rb` (including `:41`, `:69`, `:130`, `:137`, `:145`). After revert, 47/47 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23 20:23 to 22:07 |
| Ruby lines covered | 3136 (1571 code), per `route-groups.md` |
| Rust added | 6665 net (db 2173, routes 4492 net), plus 700 scripts |
| Commits | `fb6dc1a275f`, `16865ce913a`, `ee2e53359b7`, `1eff0196184`, `4f3f91f3321`, `99a9bc0ef41`, `df605331737`, and this report |
| Shared-layer changes | none (`pub mod enrollments_store;` in `crates/db/src/lib.rs` via `register-line.sh` only) |

**What slowed me:** another worker broke `canvas-db` on the shared checkout early on, so I built from a detached worktree `/scratch/wt/enrollments` (removed after confirming `cargo check -p canvas-server` passes cleanly on HEAD). ActiveRecord's `include_root_in_json` wraps both `enrollment_term` and each `enrollment_dates_override` in non-API `TermsController` JSON.
