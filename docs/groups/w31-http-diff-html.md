# w31 http-diff-html: rendered-page parity

Slot 15, Opus medium, 2026-12-18 12:40Z to 22:40Z. Base be1c10cb9fa.

## Harness

`rust/scripts/http-diff-html/`: `seed.rb` empties the slot DB and builds a
course (teacher, two students, account admin, site admin, assignments,
topic, announcement, page, module, quiz, files, event, conversation, and
deleted assignment/topic/quiz). `pages.py` GETs 87 page/role cases from
Rails and from Rust on the same DB, with a frozen clock, and compares
status, Location (JWT claims without `jti`), all headers except per-request
ones (Set-Cookie compared by name and attributes), `<title>`, `bundles.push`
JS bundles, script srcs, stylesheets and every ENV leaf. Every redirect is
followed to its page with the cookies it set, so flash notices
(`ENV.notices`) are compared where they render. Rails answers each case
twice; a field that differs between those two is volatile and masked
(none were, apart from the signed file URL's `jti`).
Run: `SLOT=n rust/scripts/http-diff-html/run.sh [-v] [-k text] [--md out.md]`
with the slot's Rails and Rust servers up (as `both-modes.sh SLOT=n`).

## Result

| | identical of 87 |
|---|---:|
| Before (be1c10cb9fa) | 2 |
| After 30f19f6944b alone (gate build) | 65 |
| rust-port 30f19f6944b (with 9bdd4c40966's default headers) | 71 |

Diffs found and fixed (SHA below):
- `ENV.VALID_DATE_RANGE` (21 pages: course home, modules, assignments,
  assignment, edit, discussions, pages, quizzes): Rails serializes the
  `CourseDateRange` object's times in UTC (`...Z`, checked with
  `rails runner` in America/Denver); the layout localized them.
- `ENV.CONTEXTS` term on the people page: `load_all_contexts` names the
  course's term unless it is the default term; Rust sent null.
- `Vary: Accept` on layout renders for a non-browser Accept (63 pages).
  Rescue pages keep none: `render_rescue_action` sets `request.format`.
- Default security headers (`X-XSS-Protection`, `nosniff`, ...) on every
  redirect (22): fixed by w31 http-diff-api's `controller_headers`, which
  covers page responses too.

Listed, not fixed:
- `Content-Security-Policy: frame-ancestors` on 16 page redirects issued
  inside an action (deleted assignment/topic/quiz, wiki page refusals,
  `/grades`, file download, account as teacher, anonymous course and
  assignment). Rails adds it in `after_action :set_response_headers`,
  which a `before_action` redirect skips (Rust already matches those 6).
  A 302 body is never framed, so browsers see no difference. Matching it
  needs a before-filter vs action marker in every Rust `require_user`
  copy; out of scope here.

Everything else matched on all 87 cases: statuses, redirect targets,
titles, bundles, scripts, stylesheets, every ENV key and value, and the
flash notices of all 10 flash flows.

## Gates

1. Harness above: 2 -> 71 of 87 on rust-port 30f19f6944b; the 16 left
   are the listed CSP header.
2. `both-modes.sh SLOT=15`: `people/people_spec.rb` 75/75 external and
   rust; `assignments/assignment_edit_spec.rb` 44/44 in both.
3. Rust log during gate 2: 1,292 `served="rust"`, 0 proxied, 0 panics.
4. Mutant (keep only the default term, localize VALID_DATE_RANGE again,
   keep Vary on rescue pages): 40 of 87 (VALID_DATE_RANGE x21, term x2,
   404 Vary x2 newly differ); clean 65.

## Commits

- 30f19f6944b: the three fixes and the harness

Shared files touched (small): web-core `page/layout.rs`, `page/mod.rs`
(`should_apply_vary`, `LayoutRendered`), `page/env_helpers.rs`,
`page/error_pages.rs`, `page_view.rs`; db `page_env_store.rs`
(`enrollment_term_name`).
