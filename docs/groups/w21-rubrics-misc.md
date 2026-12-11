# Wave 21: rubrics-misc (slot 18)

Area: `routes/{outcomes_rubrics,chrome,inbox,context_pages,polls_ai,security,feature_flags,bookmarks,audit,microfrontends,misc,gated,block_editor_templates,release_notes,raw_request,info,page_views}` (plus `rust/crates/db/src/{misc_rows,polls_ai}.rs`), excluding `jwts_refresh` in `chrome.rs` (`auth-jwt`) and `career_experience` in `gated.rs` (`users`).

## Summary Counts

| Metric | Before (`be5a2440620`) | After (`dcf4e510039` / `rust-port`) | Delta |
|---|---:|---:|---:|
| Unregistered owned routes (`route-coverage.tsv`) | 47 | 0 | -47 |
| `cp20-rust` proxied hits in area | 0 | 0 | 0 |
| `cp20-proxied` hits in area | 0 | 0 | 0 |
| `Fallback(` in `outcomes_rubrics` | 108 | 87 | -21 |
| `Fallback(` in `chrome.rs` (incl. 10 `auth-jwt` `jwts_refresh`) | 44 | 37 | -7 |
| `Fallback(` in `inbox` | 42 | 38 | -4 |
| `Fallback(` in `context_pages` | 30 | 27 | -3 |
| `Fallback(` in `polls_ai` | 23 | 17 | -6 |
| `Fallback(` in `security.rs` | 13 | 9 | -4 |
| `Fallback(` in `feature_flags` | 12 | 12 | 0 |
| `Fallback(` in `bookmarks.rs` | 10 | 0 | -10 |
| `Fallback(` in `audit` | 9 | 9 | 0 |
| `Fallback(` in `microfrontends.rs` | 8 | 6 | -2 |
| `Fallback(` in `misc.rs` (new routes added +11 narrow guards) | 6 | 17 | +11 |
| `Fallback(` in `gated.rs` (`plugins` -2 by another wave 21 worker) | 5 | 3 | -2 |
| `Fallback(` in `block_editor_templates.rs` | 3 | 2 | -1 |
| `Fallback(` in `release_notes.rs` | 3 | 3 | 0 |
| `Fallback(` in `raw_request.rs` | 2 | 2 | 0 |
| `Fallback(` in `info.rs` | 1 | 1 | 0 |
| `Fallback(` in `page_views.rs` | 1 | 1 | 0 |
| **Total `Fallback(` across owned groups** | **320** | **271** | **-49 (-47 from `dcf4e510039`)** |

## Changed

Commit landed on `rust-port`:

- **`dcf4e510039`** — `rubrics-misc: bookmarks, 47 routes, and fallback sweep`
  - **Bookmarks (`bookmarks.rs`, `10 -> 0` Fallbacks)**:
    - Fixed `w20-users.md` update response key order and create-with-empty-name error payload (`400` validation errors).
    - Cleared all 10 remaining `Fallback(` sites (anonymous/unauthorized responses, invalid/non-numeric IDs, missing/invalid position and data shapes, cross-shard IDs).
  - **47 unregistered Rails routes (`47 -> 0` remaining across 14 controllers)**:
    - `rubrics` (7) & `rubric_assessments` (7) no-context routes in `outcomes_rubrics/no_context.rs` (including `action_not_found` cookie parity on GET routes lacking actions).
    - `errors` (3) in `chrome.rs` & `canvas_db::misc_rows::insert_error_report` (`GET /errors`, `GET /errors/:id`, `POST /errors` + `POST /api/v1/error_reports`, fixing HTML `<br />{}<!--` typo and exact `error_reports` / `delayed_jobs` DB parity).
    - `ai_experiences` (4) & `ai_conversations` (6) in `polls_ai/ai_experiences.rs` & `canvas_db::polls_ai`.
    - `discovery_pages_api` (2), `immersive_reader` (1), `external_content#oembed_retrieve` (1), `block_editors#show` (1), `analytics_hub#show` (1), `item_banks#show` (2), `career#show` (6), `search` (`all_courses`, `rubrics` API + web, 3), and `support_helpers/asset_processor` (3) in `misc.rs` & `inbox.rs`.
  - **Fallback sweep (`-58` removed on existing routes, `+11` narrow guards on newly ported routes in `misc.rs`)**:
    - `outcomes_rubrics` (`108 -> 87`): `outcome_imports` invalid `import_type` via `rescue::api_error`, `outcome_proficiency` non-array ratings, `lmgb` non-hash settings, `outcomes_api` non-array (`each`) and empty ratings (`:points_possible: nil` YAML), `outcome_groups` empty ratings + `touch_course`, `rubrics_upload_tail` `question_bank_reorder` order/empty-bank evaluation order, `rubrics_writes` user destroy missing id/assoc, `outcomes_html_extra` missing `learning_outcome_group` / `learning_outcome` / `alignment_redirect`, `outcome_results` `assign_outcome_order` invalid/non-array JSON, `html.rs` `legacy_rubric_id` and `outcomes tab disabled`.
    - `chrome.rs` (`44 -> 37`): `post_message_forwarding` JWT verification via `decode_canvas_jwt` + `403 text/plain "Invalid token"`, `horizon_validate_course` anon/unauth HTML + web session cookie on JSON, `errors` routes.
    - `polls_ai` (`23 -> 17`): cleared all 4 `polling.rs` Fallbacks (`4 -> 0`) and removed 2 `locale != "en"` unauthorized guards in `ai_experiences.rs`.
    - `inbox` (`42 -> 38`): `conversations` `remove_messages` without `remove` (`204`) and `forwarded_message_ids` `RuntimeError`s; `address_book` invalid numeric page (`INVALID_PAGE`).
    - `context_pages` (`30 -> 27`): `group roster_user` `ActiveModel::RangeError` past `i64`, `usage` invalid page (`INVALID_PAGE`), leap-year expiration fallback.
    - `security.rs` (`13 -> 9`): `redirect_proxy` 400 without `_csrf_token`, `openid_configuration` non-integer and cross-shard account IDs.
    - `microfrontends.rs` (`8 -> 6`), `block_editor_templates.rs` (`3 -> 2`), `misc.rs` (`231`, cross-shard IDs).

## Gates

All gates ran on slot 18 against the `--profile gate` musl binary.

- **Write safety** (`python3 rust/scripts/write-safety/check.py` on all 27 touched files): **`0 fallback(s) after a write`**.
- **Route coverage** (`rust/scripts/route-coverage/rust_routes.py` vs `/tmp/w21-rm-47.tsv`): **`0 / 47` remaining** (all 47 registered).
- **Gate 1 (HTTP + full DB row diff + `served.py`, slot 18) — 219/219 identical across 10 casesets**:
  - `users-w20/run.sh bookmarks`: **22/22** (`rust=22, proxy=0`)
  - `g1/run.sh bookmarks_ext`: **15/15** (`rust=15, proxy=0`)
  - `g1/run.sh rubrics_nc`: **58/58** (`rust=58, proxy=0`)
  - `g1/run.sh errors`: **15/15** (`rust=15, proxy=0`)
  - `g1/run.sh misc_unreg`: **20/20** (`rust=19, proxy=1` — RS256 ephemeral test key on `dp token ok`)
  - `g1/run.sh ai_unreg`: **19/19** (`rust=19, proxy=0`)
  - `g1/run.sh pages_unreg`: **15/15** (`rust=11, proxy=4` — `CourseShell` `"course navigation flag"` when `ams_root_account_integration` enabled)
  - `g1/run.sh block_editor_unreg`: **3/3** (`rust=3, proxy=0`)
  - `g1/run.sh search_support`: **13/13** (`rust=13, proxy=0`)
  - `g1/run.sh fallbacks_w21`: **39/39** (`rust=30, proxy=9` — in-context HTML 500s / `rubrics#show` missing with `ROOT_OUTCOME_GROUP` `js_env`)
- **Gate 2 (`both-modes.sh`, both `external` and `rust` modes, slot 18 — 22 specs, 0 Rust-only failures)**:
  - Zero-failure specs (both modes): `errors_api_spec` (2/0), `error_handling_spec` (1/0), `polls_api_spec` (17/0), `poll_choices_api_spec` (18/0), `poll_sessions_api_spec` (30/0), `poll_submissions_api_spec` (5/0), `search_api_spec` (27/0, 1p), `rubrics_api_spec` (66/0), `rubrics_index_spec` (18/0), `rubrics_form_spec` (26/0), `ai_experiences_index_spec` (14/0), `ai_experiences_create_edit_page_spec` (14/0), `microfrontends_release_tag_override_spec` (3/0), `outcome_imports_api_controller_spec` (15/0), `authentication_audit_api_spec` (52/0, 4p), `grade_change_audit_api_spec` (42/0, 3p).
  - Exact parity with pre-existing Rails failures (0 Rust-only failures across all failed example IDs): `outcome_proficiency_api_controller_spec` (54/2f), `outcome_groups_api_spec` (99/1f), `outcome_results_api_spec` (55/2f, 1p), `outcomes_api_spec` (83/23f), `course_audit_api_spec` (10/1f), `conversations_api_spec` (140/2f, 21p).
- **Gate 4 (negative control)**:
  - `gate4.sh /scratch/wave21/rubrics-misc/gate4.patch /scratch/wave21/rubrics-misc/g1/run.sh bookmarks_ext` (mutated `row.position` by `+1`): caught **8/15 diffs**, exited non-zero, and reverted cleanly.

## Remaining `Fallback(` Sites (271 total across the 17 route groups)

1. **Owned by other areas (11 sites — untouched by design)**:
   - `auth-jwt` (10): `chrome.rs` `jwts_refresh` (`1675..1845`).
   - `users` (1): `gated.rs:111` `career_experience` undestroy over active.
2. **External services, RPCs, Consul, DynamoDB, Bedrock, S3/HTTP, LLM (`rubrics-misc`, 34 sites)**:
   - `polls_ai/ai_experiences.rs` (14): `llm_conversation_base_url` HTTP service calls, `sync_index_status` / `sync_in_progress_index_statuses`, `context_file_ids` / `context_files` attachment URLs.
   - `polls_ai/smart_search.rs` (1): AWS Bedrock `index_status`.
   - `outcomes_rubrics/academic_benchmark.rs` (4): AcademicBenchmark external API & YAML plugin settings.
   - `outcomes_rubrics/outcome_results.rs` (3) & `outcomes_api.rs` (1): `outcomes_service` / external New Quizzes alignments.
   - `security.rs` (7): Consul JWKS fetch / key validation / rotation check.
   - `misc.rs` (3): MathMan Consul lookup, `oembed_retrieve` outbound HTTP fetch.
   - `release_notes.rs` (1): DynamoDB API.
   - `page_views.rs` (1): PV4 external page views store.
3. **Complex Rails callbacks, async jobs, and cross-model writes (`rubrics-misc`, 49 sites)**:
   - `outcomes_rubrics/rubrics_writes.rs` (11): `criteria_via_llm`, `format_message`, grading association replacement, auditable assignment audit events, read-only/cross-context rubric clone, assignment points update, `assert_uniqueness`.
   - `outcomes_rubrics/{outcome_proficiency,outcomes_api,outcome_groups,rubrics_llm,outcome_imports,assessment_imports,rubrics_upload_tail}.rs` (17): `propagate_changes_to_rubrics`, `rollup_calculation` callback, global outcome attachment associations, async global import, LLM progress creation, non-file multipart attachments.
   - `feature_flags` (12): `after_state_change_proc`, early access program check, audit partitions, brand sub-account, settings YAML.
   - `context_pages/undelete.rs` (7): complex model restores (`group_category` with groups, `assignment_group` with assignments/integration_data, enrollment items, HTML details, non-UTC timestamps).
   - `misc.rs` (2): `asset_processor` / `asset_processor_discussion` bulk resubmit active notification enqueue.
4. **HTML views, locales, time zones, and context `js_env` (`rubrics-misc`, 55 sites)**:
   - `outcomes_rubrics/html.rs` (17) & `outcomes_html_extra.rs` (6): legacy rubrics non-English/cross-context/not-found with `ROOT_OUTCOME_GROUP` `js_env`, `proficiency_roles_js_env`, `outcomes#show` sort/pagination, `outcome_result` non-submission artifacts, `align` non-assignment assets.
   - `context_pages/extra.rs` (19) & `context_pages.rs` (1): `group roster_user` (`enable_profiles`, time zones, pronouns, avatars, `view_statistics`, admin/services), `usage` non-UTC / multi-page `will_paginate` / group HTML / unknown `asset_code`, `object_snippet` custom `file_host` / base64, developer keys of another account.
   - `misc.rs` (6): `career` app experience render / public horizon course / affiliated account, `block_editor` unsupported context / wiki page without course.
   - `gated.rs` (2), `block_editor_templates.rs` (2), `polls_ai/ai_experiences.rs` (1), `chrome.rs` (1): feature-flagged UI views (`ada_chat_popup`, `study_assist`, `block_editor`, `horizon_course_entities`, `ai_experiences` 404 referer `send_broken_content`).
5. **Inbox GraphQL, flags, avatars, and stream items (`rubrics-misc`, 38 sites)**:
   - `inbox/address_book.rs` (11): `temporary_enrollments`, `discussion_topic` recipient search, `GetTotalRecipients` GraphQL edge cases (`rubrics-misc` / `graphql`).
   - `inbox/conversations.rs` (11): `inbox_settings` OOO, `restrict_student_access`, delayed `add_message`, `add_recipients` on private conv, `uuid` filter, differentiation tag recipients, invalid `workflow_state`, non-scalar `batch_update` id, cross-shard recipient.
   - `inbox/serialize.rs` (6), `inbox/stream_items.rs` (4), `inbox/page.rs` (4), `inbox.rs` (2): custom/gravatar avatars, generated message YAML, non-UTC/temp-enrollment/other-context stream items, non-English `translation_languages`, multi-shard.
6. **Session/request plumbing, error-report edge shapes, and misc guards (`rubrics-misc`, 84 sites)**:
   - `chrome.rs` (26): `ReleaseNote.enabled?`, `help_links` session/XHR/privacy/custom YAML, `errors` site-admin JSON / CAPTCHA / non-form / pending OTP, `CtxError::Unsupported` and `proxy::forward_parts` dispatch arms.
   - `outcomes_rubrics/{outcome_results,common,live_assessments,lmgb,rubrics_api}.rs` (22): web `outcome_rollups` non-session auth, pseudonym sort, unsupported alignment/assignment types, `style=full` assoc JSON, non-numeric/YAML/scope/dispatch guards.
   - `audit` (9): non-course assignment grade change audit, override without `course_id`, `sis`/`uuid` `api_find`, multi-shard, malformed JSON/hex.
   - `misc.rs` (6), `microfrontends.rs` (6), `security.rs` (2), `release_notes.rs` (2), `raw_request.rs` (2), `polls_ai.rs` (1), `info.rs` (1): asymmetric `services-jwt` RS256 / custom token messages, malformed YAML/session/cookie/param shapes, `redirect_proxy` `redirect_uri` shape, non-canonical release-notes account ID, `raw_request` non-form / unrouted `BadRequest`.
