# w32 http-headers

Slot 5, Opus. REST and HTML header parity, plus the logging that
depends on whether a before_action halted the request. The target: no
unexplained diffs left in the w31 replays.

Harnesses (all on slot 5, Rails `canvas-test-server-5` vs Rust
`canvas-rust-test-server-5`, same restored DB per run):

- `rust/scripts/http-diff-api/replay.py`: 1,419 GET cases (3 users),
  each comparing status, headers, body and the full DB end state.
  The DB state includes `page_views`.
- `rust/scripts/http-diff-html/run.sh`: 87 rendered pages, compared
  structurally (title, ENV keys, bundles, headers, location).
- `/dashboard-sidebar` byte diffs for teacher, student and admin.
- `/scratch/wave32/http-headers/mj`: a small minijinja renderer that
  renders `web-core/src/page/templates` with a stub context. It made
  the layout's whitespace checkable against Rails without a full build.

## Result

| Gate | Before (a3568e0d433) | After |
|---|---|---|
| API replay | 1,149 identical / 12 known / 258 differ | 1,406 / 13 / **0 differ** (build 4); 1,382 / 13 / 24 on the rebased build 5, all 24 the audit order below |
| HTML pages | 71 / 87 | **87 / 87** |
| `/dashboard-sidebar` bytes | teacher, student, admin differ | all 3 identical |
| DB end state | `context_module_progressions` id swap, Rails-only `error_reports` | unchanged (same two as at w31) |

Gate 2 (`both-modes.sh --only "external rust"`, slot 5, check-suite
examples): dashboard sidebar, coming up, teacher and dashboard specs,
new navigation, files show, and quizzes publish. Rust: 87 of 87 pass.
External: 1 failure, `dashboard_coming_up_spec.rb:115`
(`SlowCodePerformance`, Rails only).

Gate 4 (`rust/scripts/gate4.sh`): the mutant puts CSP on halted
responses too (`let csp = api || redirect`). Replay: 1,295 identical
/ 13 known / 111 differ, 104 of them on `content-security-policy`.

`write-safety/check.py`: 0 fallbacks after a write. `Fallback(`: 3 -> 3.

## What changed

### 1. Halted before_action vs refused inside the action

Rails' after_actions (`set_response_headers`: CSP `frame-ancestors`
and `store_context_meta`; `log_page_view`) are skipped when a
before_action halts. They still run when the action itself renders a
4xx. `rescue_exception` calls `set_response_headers` too.

- `session_sync::Filters { Halted, Ran }` is the single marker, with
  `Filters::mark` / `Filters::of`.
- `request_context`: CSP goes on an API response or a redirect unless
  the response is marked `Halted`.
- `page_view`: a response marked `Ran` logs a page view even on a 4xx
  (for example a `page_views#index` 403). `Halted` never logs one. An
  unmarked 4xx/5xx counts as halted, as before.
- Marked `Halted` at the before_action sites: `require_user` /
  `redirect_to_login` and its per-crate copies,
  `render_json_unauthorized`, plus local refusals in dev keys, sis
  jobs, academic benchmark, date details, module overrides, LMGB,
  gradebook history, account CSP, terms, tokens and profile pics.
- `ApiError` Unauthorized/Unauthenticated renders and
  `render_unauthorized_action` are `Ran` (`authorized_action` inside
  the action).
- `load_user` is a prepended filter. A refused token stops the request
  before `set_pre_response_headers`, so the response gets no `o=`/`n=`
  meta (`Ctx::load` calls `skip_action_meta`).

### 2. x-canvas-meta context (`t=`/`i=`)

The per-path rules are replaced by the route table:

- `rust/docs/get-context.tsv` lists every controller#action whose
  before_action chain or action body runs `get_context`.
  `rust/scripts/get-context/generate.rb` produces it (rails runner; it
  evaluates `only:`/`except:`).
- `page_view::route_context` applies `get_context`'s precedence to the
  route's params: course, account (`self` and `site_admin`), group,
  user, section, then the current user on the user-context paths. On a
  404 the context is kept only if the row exists.
- Actions that set `@context` themselves call `set_context` /
  `default_context`: appointment groups, group category, calendar
  events for a user, and `account_notifications#user_index` with
  `include_all`, which goes through `require_account_context`.
- A before_action that raises before `get_context` calls `no_context`:
  the peer reviews section lookup and course pacing's `load_context`.

### 3. HTML whitespace

The layout templates (`layout.html`, `nav_header.html`,
`static_notices.html`, `mobile_embed.html`) now follow the ERB line for
line. A trimmed `<% %>` line disappears; a `<%= %>` line keeps its
indent and newline even when the value is empty. Other fixes:

- The trailing newline.
- The 404 body: one `error_pages::not_found_content` replaces nine
  copies, with the view's two leading blank lines.
- `/dashboard-sidebar`: the template's leading blank line, the two
  indented `render` lines of the teacher block, and the new-course
  form prefix.
- `courses/_recent_event` and `_recent_feedback` items, and the
  more-link indent in `shared/_event_list`. These partials are shared
  with the course home sidebar.

### 4. Small items

- Quiz `submission_users` follows `Api.jsonapi_paginate`: the base URL
  with the sorted query, meta in `LINK_PRIORITY` order, Link header in
  `PAGINATION_PARAMS` order, root before meta. Students are ordered by
  `sortable_name COLLATE "und-u-kn-true"` (`best_unicode_collation_key`).
- `activity_stream`: `serde_json::Map::remove` is a swap_remove under
  `preserve_order`, so it moved `user` into `id`'s slot. Now
  `shift_remove`.
- Group category CSV export: `order("users.sortable_name")`.

### 5. `global_base`

`session_sync::global_base` is a `Mutex<Option<i64>>`.
`X-Canvas-Test-Reset` clears it (`forget_global_base`), as Switchman
drops `Shard.default`. The safe-domain file verifier now writes
`attachment_id` and `root_account_id` as global ids, as
`AccessVerifier.generate` does. That was the HTML harness's last diff.

## Known (replay.py `KNOWN`)

- `planner/items` ETag (6): Rails keys it on a new random UUID every
  request (from w31).
- `users/:id/enrollments` (3): Rails raises `PG::SyntaxError` (from w31).
- Quiz `submission_users` serialization (4, new):
  `QuizSubmissionUserSerializer`'s hash has both `:id` and `"id"`, so
  Rails writes `"id"` twice. The parsed JSON is the same.

## Left

- Order of unordered queries (no ORDER BY in Rails):
  - `audit/grade_change/*` `linked.users` (`User.where(id:)`): 0 to 24
    diffs per run (24 at baseline, 0 on build 4, 24 on build 5). Rust
    runs the same unordered query. Heap order shifts when earlier
    requests in a run UPDATE a user row, which moves its tuple.
  - `assignment_groups` `assignment_visibility`: seen once.
  Neither is in KNOWN: a key on the template would hide real value
  diffs.
- Full HTML pages are not byte-identical outside the layout: page
  bodies (course home, modules and so on) have their own whitespace
  drift. The replay byte-compares only the 404 pages; the HTML harness
  compares structure.
- Layout branches the 404 page doesn't reach were translated from the
  ERB but not byte-checked: masquerade, footer, wizard and fixed
  bottom.
- `course_paces` with a valid `enrollment_id` / `course_section_id`:
  Rails' `@context` is the Enrollment/CourseSection. No replay case
  covers it.
- `users#admin_merge` 401 page view (brief item 1) has no replay case.
  The halted/ran rule covers it, but no gate ran it.

## Extra item: MissingTemplate 500 page (from W32 styleguide)

`25c579326f0`. `/styleguide?format=json` and `/styleguide.json` had
3 lines that differed from Rails:

- The cookie consent script and `Object.assign(ENV, {})`: Rails'
  `request.format` reads `?format=json` as well as the path suffix,
  so its `js_env` stayed off. The error pages' `request_format` now
  falls back to the query's `format` param.
- The indented error div: `400_message` and `500_message` leave
  `"\n\n"` before the div. Both copies of the content now start with
  it (`error_message_content` and `rescue.rs`).

Gates:

- Byte-identical to Rails for teacher, ta, student and admin on both
  URLs.
- API replay: 1386 / 13 / 20. All 20 are the grade_change order flake
  listed under "Left".
- HTML harness: 87/87.
- Gate 2 (rust mode, the same 7 spec files): 87/87.
- Gate 4: a mutant without either fix brought back all 3 lines.
