# Wave 6: the proxied tail after checkpoint 5

Checkpoint 5 (HEAD `f458068fb2a`, fixes through `9c2e8804190`) served 80,840 requests in Rust (88.7%) and proxied 10,248: 8,369 named `Fallback`s across 701 reasons, and 1,879 requests to routes Rust never registered. The goal is zero proxied requests. Each worker owns an area and drives **every** fallback and unregistered route in that area toward zero, largest first. Don't stop at the examples below.

Rankings, from `rust/runs/cp5-rust/rust-*.log`, in `rust/oracle/checkpoints/cp5-ids/`:
- `fallbacks-by-area.tsv`: area, count, reason. Grep your area (for example `^routes/modules`).
- `fallbacks.txt`, `fallback-specs.tsv`: reasons by count, and the spec files that hit each.
- `graphql-proxied.txt`: proxied GraphQL operations by count.
- `unregistered.txt`: proxied routes Rust never registered, with ids replaced by `:id`.
- `rust/runs/cp5-rust/traffic/*.tsv`: every request each spec file sent. Grep it to find the specs behind a route.

| Slot | Worker | Owns | Start with |
|---:|---|---|---|
| 1 | modules-html | `routes/modules*` HTML views (`html*.rs`, new files) | `context_modules#index HTML view` (959), `items_html` (313), `bulk_items_html` (27), `progressions` HTML (19), `module_html` |
| 2 | modules-writes | `routes/modules*` writes and the modules API | `add_item` (55), `update` (43), `update_item` (35), `module_items_api` update (33) and create (20), `context_modules_api update side effects` (25), DA filter (21), `item_sequence mastery_paths` (20), unregistered `POST /courses/:id/modules/` (27) |
| 3 | graphql-discussions | `routes/graphql/ops_discussions.rs` | `GetStudentEntriesDiscussionQuery` (66), `CreateDiscussionTopic` (56), `CreateDiscussionEntry` (48), `UpdateDiscussionTopic` (41), `UpdateDiscussionEntry`, read-state mutations, gated/locked entries (43), locked topic (20), non-course topics (45) |
| 4 | graphql-rest | `routes/graphql/ops_wave6.rs` (new ops), plus the fallbacks in `ops_grading.rs`, `ops_dashboard.rs`, `ops_inbox_outcomes.rs`, `ops_modules.rs`, `ops_extra.rs`, `ops_batch*.rs` | every other proxied operation in `graphql-proxied.txt` (`GetAssignments` 32, `getCoursePeopleQuery` 29, `GetRecentGrades` 27, `GetStudentAssignment` 18, `CreateStudentSubmissionComment` 15, ...) and the `graphql:` fallbacks outside discussions |
| 5 | page-shell | `page/`, `auth.rs`, `routes/chrome.rs`, `crates/db/src/{unported,nav_tabs,blueprint_ui}.rs` | `k5 account` (439), `non-form request body` (78), `session state` (76), `course state or root` (76), locale/time zone/pronouns (71), root locale (53), `LTI tools` (47), layout feature flag (32), unregistered `/api/session` (73); the RCE `RICH_CONTENT_APP_HOST` and services JWT (unblocks the pages fallback from `d906aaa095e`) |
| 6 | assignments | `routes/assignments*`, `crates/serializers/src/assignment*.rs` | `assignment_json discussion_topic` (105), `classic student view` (70), complex params (53), rubrics on show, `assignment_groups` needs_grading_count for checkpointed discussions on show (`7db44f89ed7`), edit redirect params and `turnitin_enabled` (`91b5a5997bd`) |
| 7 | courses | `routes/courses*` | `non-empty classic modules` (93), `course update complex field` (44), `courses#create` (36), unregistered `/courses/:id/settings` (124) and `POST /api/v1/courses/:id/settings`, the `/courses/:id` parity diffs listed in the blueprint fix (relative URLs, `DISCUSSION_CHECKPOINTS_ENABLED`, CSS order, crumb id) |
| 8 | submissions | `routes/submissions*`, `routes/speedgrader*`, `crates/serializers/src/submission*.rs` | `submissions_api#update grading/complex write` (257), `submission_attempt_json discussion checkpoints` (110), `speed_grader.json submission attachments` (38), unregistered `POST /courses/:id/assignments/:id/submissions/:id` (30) |
| 9 | dashboard-calendar | `routes/dashboard*`, `routes/calendar*` | `widget or educator dashboard` (218), dashboard sidebar teacher todo (35), complex calendar_event update (37), auto-subscription account calendars on `/calendar2` |
| 10 | discussions-pages | `routes/discussions*`, `routes/pages*` | discussion update complex params (41), group-context pages, `wiki_page assignment_json` (33), `api_user_content` (53), module prerequisite and sequential-progress locks for pages (`9c2e8804190`; port the lock into the policy crate) |
| 11 | users-accounts | `routes/users*`, `routes/accounts*`, `routes/auth*`, `routes/profile.rs` | unregistered `/accounts/:id/settings` (220), `POST /accounts/:id` (71), `/profile/settings` (70), theme editor; `page views` (79); the `users#masquerade` bug (checks `become_user` against the masqueraded user, not the real one); the unverified leftovers in `/scratch/w13-unverified` |
| 12 | quizzes | `routes/quizzes*` | every quiz fallback, unregistered `POST /api/v1/courses/:id/quizzes` (32, take it from `routes/courses` with a one-line move commit), quiz questions, classic update, history, question banks |
| 13 | grading-lti | `routes/gradebook*`, `routes/grading_config*`, `routes/enrollments*`, `routes/outcomes_rubrics*`, `routes/lti*` | `gradebooks#grade_summary grading periods` (58), `gradebook/update_submission` (38), rubrics POST (17), `grading_rubrics` (12), `log_api_asset_access` (39), `sections#show` HTML (36), `/api/lti/tool_settings` (17) |
| 14 | smalls | `routes/{groups_collab,files,eportfolios,dev_keys,migrations,inbox,sis_jobs,feature_flags,audit,polls_ai,pacing,accessibility}*` | collaborations (45), conferences (44), groups files (42), file uploads (67), `media_attachments_iframe` (53), `content_migrations` (69), accessibility (40), eportfolios, dev keys; the 3 `scopes_api_controller_spec` failures (regenerate `lib/api_scope_mapper.rb`) |

A fallback reason can live in a shared file (`page/`, `api/`, `ctx.rs`, a serializer). Change shared code only as the recipe says: backwards-compatible, in its own small commit, named in the report.

Lessons from wave 5, now rules:
- Commit once per finished target, not per edit. Every guarded commit compiles `canvas-web` while git holds the index lock, so commits queue behind each other.
- Kill only your own slot's processes and containers. Never use `pkill -f` with a pattern that matches other slots (wave 5 killed other workers' runs this way). A `pgrep -f` wait loop must not match its own command line.
- A newly ported route must pass gate 1 (HTTP parity) before it counts. Wave 5's graphql-modules skipped it.
- Gemini leftovers were the source of every wave 5 security finding (CSRF token unmasked, open redirect on `return_to`, login checked before the sub-account check). Check redirects, tokens and authorization order yourself.
