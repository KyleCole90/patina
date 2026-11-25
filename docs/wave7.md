# Wave 7: the proxied tail after checkpoint 6

Checkpoint 6 (HEAD `5e8b35b8719`, fixes through `05b249617d7`) served 83,656 requests in Rust (91.6%) and proxied 7,643: 6,235 named `Fallback`s across 662 reasons, and 1,408 requests to routes Rust never registered. The goal is zero proxied requests. Each worker owns an area and drives **every** fallback and unregistered route in that area toward zero, largest first. Don't stop at the examples below.

All workers run on Claude Opus at low effort, and usage is limited. Finish and commit one target before starting the next, so that if the run stops, finished work survives.

Rankings, from `rust/runs/cp6-rust/rust-*.log` (made by `ruby rust/scripts/rank-tail.rb rust/runs/cp6-rust rust/oracle/checkpoints/cp6-ids`), in `rust/oracle/checkpoints/cp6-ids/`:
- `fallbacks.txt`: reasons by count. `fallbacks-by-area.tsv`: source directory, count, reason (`?` means the reason string isn't a literal; grep for it).
- `fallback-specs.tsv`: count, reason, and up to 8 spec files that hit it.
- `graphql-proxied.txt`: proxied GraphQL operations by count.
- `unregistered.txt`: proxied routes Rust never registered, with ids replaced by `:id`.
- `rust/runs/cp6-rust/traffic/*.tsv`: every request each spec file sent. Grep it to find the specs behind a route.

| Slot | Worker | Owns | Start with |
|---:|---|---|---|
| 1 | page-k5 | K5 code in `page/`, `routes/k5*`, `crates/db/src/unported.rs` K5 rows | `k5 user` (442) and every other K5 fallback |
| 2 | layout-dashboard | `page/layout.rs`, `routes/dashboard*`, `routes/calendar*` | `layout feature flag` (250, blocks the widget dashboard), then the dashboard and calendar fallbacks |
| 3 | page-shell | the rest of `page/`, `auth.rs`, `routes/chrome.rs`, `api/` | `non-form request body` (78), `course state or root` (77), `user locale, time zone or pronouns` (72), `LTI tools` (64), `root account setting` (64), `root locale, time zone or services` (62), `CSRF token` (17), `masquerade permission check` (12), unregistered `GET /api/session` (51) |
| 4 | graphql | `routes/graphql/ops_wave7.rs` (new ops) and fallbacks in the other `ops_*.rs` | every operation in `graphql-proxied.txt`: `GetStudentEntriesDiscussionQuery` (63), `Selective_Release_GetStudentsQuery` (35), `GetPreferredLanguage` (35), `GetGradeSummary` (32), `LearningOutcomesGroupQuery` (30), ... |
| 5 | submissions-writes | `routes/submissions*` write handlers | `submissions_api#update grading/complex write` (258), `final grade override` (22), `submissions#create` submit_homework (28), unregistered `POST /courses/:id/assignments/:id/submissions/:id` (30) |
| 6 | submissions-reads | `routes/speedgrader*`, `crates/serializers/src/submission*.rs`, `routes/submissions*` read handlers | `submission_attempt_json discussion checkpoints` (110), `submissions#show without ?preview` (53), `submission_json submission_comments` (29), speedgrader (87), turnitin data, quiz submission history |
| 7 | assignments | `routes/assignments*`, `crates/serializers/src/assignment*.rs` | 447 fallbacks: `assignments#show classic student view` (70), `assignment_json discussion_topic sub_assignment` (56), `assignment complex param` (53), `assignment_groups master_course_status` (21) |
| 8 | modules | `routes/modules*` | 435 fallbacks: `context_modules#add_item` (55), `#index V2 student view` (52), `#update` (43), `#update_item` (35), `module_items_api update` (33), `module_assignment_overrides bulk_update` (17), unregistered `POST /courses/:id/modules/` (27) |
| 9 | courses | `routes/courses*` | 385 fallbacks: `courses#show non-empty classic modules` (93), `courses#create` (36), `update_api specialized settings` (34); unregistered `GET /courses/:id/settings` (124); drafts in `/scratch/wave6-cancelled/courses/` |
| 10 | discussions-pages | `routes/discussions*`, `routes/pages*` | 444 fallbacks: `discussion_topic#update complex params` (38), `wiki_page assignment_json` (33), `api_user_content` (63), `html_message needs CanvasSanitize` (33), `locked_for module prerequisites` (23) |
| 11 | users-accounts | `routes/users*`, `routes/accounts*`, `routes/auth*`, `routes/profile.rs` | `page views` (79), `Account.default creation` (23), unregistered `POST /accounts/:id` (71), `GET /profile/settings` (70, never send `sis_user_id` without the permission), avatars, theme editor |
| 12 | quizzes | `routes/quizzes*` | 216 fallbacks, unregistered `POST /courses/:id/quizzes/:id/questions` (32), `.../submissions` (25), `POST /courses/:id/quizzes/:id` (25); a security-fixed draft is in `/scratch/wave6-cancelled/quizzes/classic_writes.secfix.rs` |
| 13 | grading-lti | `routes/gradebook*`, `routes/grading_config*`, `routes/enrollments*`, `routes/outcomes_rubrics*`, `routes/lti*`, `routes/pacing*` | unregistered `POST /courses/:id/gradebook/update_submission` (39), `current_grading_period_scores` (14), every fallback in those areas |
| 14 | files-smalls | `file_store.rs`, `routes/{files,groups_collab,eportfolios,migrations,inbox,audit,jobs,polls_ai,dev_keys,sis_jobs,feature_flags,accessibility}*` | unregistered uploads (`POST /api/v1/courses/:id/files` 39, `/api/v1/users/self/files` 28), `content_migrations` (69), `media_attachments_iframe` (54), `groups/:id/files` (42), collaborations (45), conferences (61), eportfolio (26), `groups/show` (21), `jobs#index` (13) |

A fallback reason can live in a shared file (`page/`, `api/`, `ctx.rs`, a serializer). Change shared code only as the recipe says: backwards-compatible, in its own small commit, named in the report.

Rules (from waves 5 and 6):
- Commit once per finished target, not per edit. Every guarded commit compiles `canvas-web` while git holds the index lock, so commits queue behind each other.
- Kill only your own slot's processes and containers. Never `pkill -f` a pattern that matches other slots. A `pgrep -f` wait loop must not match its own command line.
- A newly ported route must pass gate 1 (HTTP parity) and gate 2 (specs in both modes) before it counts.
- Check redirects, tokens, and authorization order yourself. Never widen what a user can see: match Rails' permission checks, including section limits, differentiated visibility, and the context a file belongs to.
- A fallback whose Rails behavior Rust can't reproduce deterministically (for example, rows with no `ORDER BY`) stays a fallback. Say so in the report.
