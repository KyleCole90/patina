# w31 http-diff-api: byte-level REST API parity

Worker: W31 opus: http-diff-api, slot 14, base be1c10cb9fa.

## The harness (rust/scripts/http-diff-api/)

- `capture.py OUT.json RUN_DIR...` turns check-suite run logs (Rails
  `server-*.log`, Rust `rust-*.log`) into API route templates (ids become
  `:id`) with hit counts, their most common paths and query strings.
  cp29-rust + ext3 gave 3,466 templates from 121,795 requests (839 GET
  templates, 108,932 hits).
- `seed.rb` (run with `rails runner` on the slot DB) builds one course
  world: account, sub account, term, grading periods, two courses,
  teacher/student/student2/TA/observer/admin, assignments with an
  override, submission + grade + comment, outcome, rubric, topic,
  announcement, pages, quiz, modules, folders/file, groups, calendar
  event, appointment group, planner note, conversation, custom column,
  progress. It writes the ids to `ids_$SLOT.json`.
- `replay.py ROUTES.json [filter]` maps each GET template with at least
  MIN_HITS hits onto the seed (path segments and query ids), restores the
  seed snapshot, plays the whole sequence on Rails and then on Rust as
  teacher, student and admin, and compares status, normalized headers
  (Link, ETag, caching, content type, security headers, x-canvas-meta
  without the per-process timings, user id headers, cookie names), and JSON
  bodies (key order, null vs missing, missing/extra keys, list length,
  number and date formats, values). It also diffs the DB end state, with
  unfrozen timestamps masked. It writes `replay.jsonl` and a table by route
  family. `KNOWN` holds the diffs that can't be fixed, each with its reason.

Run: `setup.sh` (seed + snapshot), start both slot servers, then
`OUT=<dir> python3 rust/scripts/http-diff-api/replay.py <dir>/routes.json`.

## Result

1,419 cases (473 GET templates x 3 users; 105 more templates could not be
mapped onto the seed).

| run | identical | known | differ |
|---|---:|---:|---:|
| cp30 binary (be1c10cb9fa) | 0 | - | 1,419 |
| cp30, ignoring the missing default headers | 711 | - | 708 |
| after this work | 1,165 | 12 | 242 |

Of the 242 cases that still differ, 183 differ only in a header
(x-canvas-meta context or CSP; see below). 59 differ in body or status:
27 HTML 404 whitespace, 24 audit user order, 6 key order, 2 CSV.

DB end state: identical except `context_module_progressions` (the same two
rows with their ids swapped: the sequence creates them in a different
order) and `error_reports` (Rails' 500 below).

### By family (families with a diff; 148 more have none)

| family | cases | identical | known | differ | unmapped |
|---|---:|---:|---:|---:|---:|
| courses/assignments | 78 | 50 | 0 | 28 | 0 |
| audit/grade_change | 72 | 48 | 0 | 24 | 0 |
| courses/quizzes | 69 | 64 | 0 | 5 | 12 |
| courses/pages | 51 | 50 | 0 | 1 | 6 |
| courses/discussion_topics | 33 | 31 | 0 | 2 | 9 |
| courses/modules | 27 | 26 | 0 | 1 | 0 |
| calendar_events | 12 | 6 | 0 | 6 | 0 |
| appointment_groups | 12 | 8 | 0 | 4 | 0 |
| courses | 12 | 9 | 0 | 3 | 0 |
| courses/mastery_paths | 12 | 10 | 0 | 2 | 0 |
| accounts/terms | 9 | 6 | 0 | 3 | 0 |
| users/folders | 9 | 0 | 0 | 9 | 0 |
| users/files | 9 | 0 | 0 | 9 | 0 |
| accounts/site_admin | 9 | 0 | 0 | 9 | 0 |
| planner/items | 6 | 0 | 6 | 0 | 0 |
| group_categories/groups | 6 | 0 | 0 | 6 | 0 |
| courses/course_pacing | 6 | 3 | 0 | 3 | 0 |
| accounts/developer_keys | 6 | 2 | 0 | 4 | 0 |
| group_categories/users | 6 | 0 | 0 | 6 | 0 |
| users/features | 6 | 0 | 0 | 6 | 0 |
| users/calendar_events | 6 | 0 | 0 | 6 | 0 |
| users/enrollments | 6 | 0 | 6 | 0 | 0 |
| accounts/account_calendars | 6 | 0 | 0 | 6 | 0 |
| users/todo | 6 | 0 | 0 | 6 | 0 |
| users/activity_stream.json | 6 | 4 | 0 | 2 | 0 |
| users/favorites | 6 | 0 | 0 | 6 | 0 |
| global/outcomes_import | 6 | 0 | 0 | 6 | 0 |
| users/activity_stream | 6 | 0 | 0 | 6 | 0 |
| accounts/account_notifications | 6 | 3 | 0 | 3 | 0 |
| users/groups | 6 | 0 | 0 | 6 | 0 |
| appointment_groups/users | 6 | 2 | 0 | 4 | 0 |
| group_categories | 6 | 0 | 0 | 6 | 0 |
| appointment_groups/groups | 6 | 2 | 0 | 4 | 0 |
| jobs2/queued | 6 | 0 | 0 | 6 | 0 |
| group_categories/users.json | 6 | 0 | 0 | 6 | 0 |
| courses/gradebook_history | 6 | 4 | 0 | 2 | 0 |
| courses/activity_stream | 3 | 0 | 0 | 3 | 0 |
| users/tabs | 3 | 0 | 0 | 3 | 0 |
| accounts/grading_period_sets | 3 | 2 | 0 | 1 | 0 |
| courses/late_policy | 3 | 2 | 0 | 1 | 0 |
| courses/learning_mastery_gradebook_settings | 3 | 2 | 0 | 1 | 0 |
| accounts/visible_calendars_count | 3 | 0 | 0 | 3 | 0 |
| users/temporary_enrollment_status | 3 | 0 | 0 | 3 | 0 |
| users/user_generated_tokens | 3 | 0 | 0 | 3 | 0 |
| calendar_events/visible_contexts | 3 | 0 | 0 | 3 | 0 |
| group_categories/export | 3 | 0 | 0 | 3 | 0 |
| accounts/developer_keys.json | 3 | 1 | 0 | 2 | 0 |
| users/upcoming_events | 3 | 0 | 0 | 3 | 0 |
| users/avatars | 3 | 0 | 0 | 3 | 0 |
| courses/csp_settings | 3 | 2 | 0 | 1 | 0 |
| users/profile.json | 3 | 0 | 0 | 3 | 0 |
| (148 other families: no diffs) | 828 | 828 | 0 | 0 | 78 |
| **total** | 1419 | 1165 | 12 | 242 | 105 |

## Fixed

Shared (web-core, commit A):

- Rails' `config.action_dispatch.default_headers` (x-xss-protection,
  x-content-type-options, x-download-options,
  x-permitted-cross-domain-policies, referrer-policy) on every controller
  answer, routing 404s included; static files get none.
- `set_response_headers`' CSP `frame-ancestors 'self' <host>;` on API
  answers, and `store_context_meta` (t=/i=) on a rendered 4xx/5xx too. A
  halted before_action skips both (`Filters::Halted`). An account route's
  `get_context` account is the fallback context.
- X-Canvas-User-Id on a failed answer (Rails sets it in a before_action);
  the OTP and authenticity-token halts still drop it (`NoUserIdHeader`).

Areas and db (commit B):

- audit grade_change: Rust 500 (`api_user_content` description not
  prerendered); linked users/accounts in heap order like `User.where(id:)`.
- submissions for_students grouped: heap order like the unordered
  `Submission.active.where(...)` scope.
- user file quota: the root-account lookup counted the dummy account 0
  (100 MB instead of 50).
- accounts index/horizon: `params[:include] || params[:includes]` as is, a
  scalar matching by substring (Ruby `String#include?`); `global_id` from the
  request's default shard, not the once-per-process cached base.
  sub_accounts recursive: `PaginatedCollection.build` links.
- peer_reviews: `section_id` param; sessionless launch with an unknown tool
  redirects with the flash like Rails; files create: CORS and JSON content
  type on a bodyless 4xx; file access logs for group and user contexts;
  calendar visible_contexts creates default assignment groups like Rails;
  gradebook feed Link keeps the request query; outcome mastery distribution
  points as integers; quiz outstanding submissions key order; wiki page
  404s are `require_wiki_page` halts.

## Left, with reasons

- **x-canvas-meta context, 160 cases, header only.** Rails sets `@context`
  per controller: some controllers have no `get_context` (users/:id/colors
  and similar), and some before_actions halt before or after it. Rust takes
  it from the handler or the path. The t=/i= pair only feeds request
  logging; no API client reads it. Matching it means one rule per
  controller. Lowest-value diff in the table.
- **CSP, 47 cases, header only.** Rails before_actions that halt
  (require_site_admin on developer_keys and jobs2, outcomes_import,
  user_generated_tokens, avatars, date_details 403s) skip
  set_response_headers. The Rust handlers answer those 4xx from inside the
  action. Each one needs `Filters::Halted` at its site, as the wiki pages
  have now.
- **HTML 404 whitespace, 27 cases.** The HTML error layout's whitespace;
  owned by http-diff-html (note left in its notes dir).
- **audit linked users order, 24 cases.** Rails' `User.where(id:)` has no
  ORDER BY. Both sides now return heap order, but Rails and Rust update user
  rows at different moments in the sequence, so the physical order differs.
  Not reproducible across implementations.
- **quiz submission_users (key order + Link), 4.** Rails' AMS output has
  duplicate `id` keys and its own meta/pagination order. A larger serializer
  port; left.
- **activity_stream.json submission item key order, 2.** Rust puts `user`
  before `user_id`, and the item ends with `score` in Rails. The
  submission_json path that builds it was not found in time.
- **group_categories/:id/export, 2.** A CSV body; the export runs at a
  different moment, so its rows aren't comparable.
- **Known (12):** planner/items ETag (Rails keys it on a random uuid from a
  null cache) and users/:id/enrollments (Rails raises PG::SyntaxError on
  `state[]=current_future_and_restricted`; Rust answers).
- **Unmapped (105 templates)**: paths with ids the seed has no row for
  (polls, eportfolios, jobs2 ids, course_copy, observer_alerts, quiz
  submission questions, authentication providers, collaborations).

## Gates

- Gate 1: the replay above (Rails and Rust from the same seed snapshot,
  status, headers, body, DB end state).
- Gate 2 (both modes, slot 14, external vs rust): grade_change_audit,
  course_audit, authentication_audit, wiki_pages_api, accounts_api,
  peer_reviews_api, gradebook_history_api, outcome_results_api,
  outstanding_quiz_submissions, auth, external_tools_api,
  files_controller_api, calendar_events_api, submissions_api. In each file
  the Rust failures are a subset of the Rails ones (calendar_events: Rust 7,
  Rails 10; files: Rust 37, Rails 38). One exception: accounts_api:1787
  (`/settings/environment`, not touched here) failed in both modes in the
  first run and in Rust mode alone in the second. It is order-dependent.
  accounts_api:426 (global_id) failed in Rust mode on the first build and
  passes after the global_id fix.
- Gate 4 (rust/scripts/gate4.sh): a mutant that skips the controller
  default headers (`if false && (controller || routing_error)` in
  request_context.rs). The accounts-family replay then reports 0 of 180
  cases identical (every case shows `x-content-type-options: nosniff` vs
  none), where the clean binary has 149 of 180 identical or known.
- write-safety: 0 fallbacks after a write.

## Commits

- 9bdd4c40966 Send Rails' default headers from Rust controllers (web-core)
- d6ffbb6d4ed Fix REST API diffs the w31 replay found (areas + db)
- this report and rust/scripts/http-diff-api/ in the commit that adds them
