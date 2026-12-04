# w17 rows-locale

Slot 4. 2026-12-04. Log: /scratch/wave17-leftovers/rows-locale/LOG.md.
Gate scripts: `rust/scripts/rows-locale/` (`run.sh rows|locale|user_writes`,
`gate2.sh`), on shared-errors' harness (`GATE_CASES`).

## What each family refused, and the one fix
- **"... row" (105 sites).** A re-read by id of a row the request already
  loaded (current user, domain root, a course or account by foreign key)
  or of the path's context (`CourseShell`/`AccountShell::load`, anonymous
  quizzes#show). Every query is a plain `WHERE id = $1`. For the path
  context Rails' `get_context` raises `RecordNotFound`; the rest can only
  miss on a delete mid-request. All now answer `Fallback::NOT_FOUND`
  (Rails' 404, rendered by Rust). Kept: roster_user's profile read, which
  filters deleted users (a real gap, not a missing row).
- **API "English only" guards (~45 sites in 12 files).** Each area copied
  `set_locale` and refused any locale column that was set, `en` included.
  Now one `api::locale::english(ctx, Context)`: the crumb's
  `infer_locale` pass (with Rails' `browser_locale` save) and the
  context's pass, over `page::locale::sources` (now taking a `Ctx`).
  `session[:locale]` is read for its value (`Session.locale`), so the
  session source no longer falls back. `effective_locale` (user APIs) is
  one `infer` pass, so non-English browsers are served there.
- **Locale writes.** users#update, profile#update and users#create save
  any available locale (`validates_locale`); the answer keeps the locale
  inferred before the save, as `I18n.locale` does.
- **Found on the way.** `users::set_browser_locale` now writes
  `preferences = '--- {}'` when NULL, as Rails' `update_attribute` does
  (every Rust browser_locale save differed before). A logged-out API 401
  is translated (`api::locale::anonymous_401` in `api::run`) when the
  path's context wouldn't change the locale.
- The cp16 hit ("page in a locale", assignments new/edit/show in `is`) was
  already fixed by `92f8f22438d`, after cp16's binary; gate 2 below.

## Commits
| SHA | What |
|---|---|
| 23f99f01cfa | db (shared): `set_browser_locale` writes `preferences` like Rails |
| dbdcf8c97fc | shared: `api::locale::{Context, infer, english, anonymous_401}`, `page::locale::sources` over `Ctx`, `Session.locale`, the 401 hook in `api::run` |
| d75ac20e39d | 72 files: row sites to `Fallback::NOT_FOUND` (incl. `page/context.rs`, `rce.rs`, `shell.rs`), the 12 guards on `english`, locale writes |
| baf1d1d3eb2 | gate scripts; shared-errors `diff.py` takes `GATE_CASES` |
| (this) | report |

## Counts (HEAD cb7cd1dea78 -> after)
Family grep (`Fallback\("[^"]*(user row|root account row|course row|course
env row|account row|locale)`): 233 -> 67. All `Fallback(` in crates:
8702 -> 8536 on the same base (HEAD is 8433 after the other workers).

## Gates
- Gate 1, slot 4, both servers, full DB diff on every locale/write case:
  - `rows` (missing course/account under 8 page routes x teacher, student,
    logged out, XHR, plus 4 real pages): 31/31, 23 served by Rust.
  - `locale` (14 API routes x 11 locale setups: plain, no header, browser
    es, `is,en`, user en/es, course en/is, root en, logged out): 145/154.
    The 9: `conversations/unread_count` x7, a handler with no locale step,
    so Rails' `browser_locale` save is missing (left, below); pages API x2,
    where Rails differs from itself (the proxied `course-is` case is Rails
    on both sides and differs the same way: Rails saves `browser_locale`
    only with a warm cache).
  - `user_writes` (locale es/en/""/is/xx x Accept-Language en/es on
    users#update, profile#update, users#create; other user; logged out):
    32/32, 18 by Rust (`xx` goes to Rails). profile#update JSON key order
    differs between two Rails runs too.
  - Rerun on the final build (HEAD cb7cd1dea78 + these): rows 31/31,
    locale 145/154 (the same 9), user_writes 32/32.
- Gate 2, both modes, check-suite ids, release build of cb7cd1dea78 +
  these changes: courses_api 427, sections_api 79, group_categories_api 70,
  context_modules_api 98, wiki_pages_api 55, conversations_api 117,
  search_api 26, users_api 274, user_profiles_api 12, terms_api 47,
  selenium assignments_spec 118 (includes the `is` course locale example),
  profile_spec 51, coursepaces_landing_page 21: 1,395/1,395 in both modes.
- Gate 3 (during gate 2): 3,061 served by Rust, 0 proxied, 0 fallbacks.
- Gate 4 (own target dir `/scratch/cargo/w17-rows-locale-g4`): `english()` never refusing:
  the `es`/`is`/root-en subset drops to 46/56: tab labels, the default
  term's name and the 403 text come back in English where Rails translates
  them. Reverted (that build was never committed).
- write-safety check.py: no new findings against HEAD (150 vs 151); the
  groups#create communities path, which the guard reaches after a
  find_or_create, is annotated.

## Left, and why
- Rails' `browser_locale` save runs at the request's first translation,
  whatever the action. Handlers with no locale step (unread_count and any
  other unguarded handler) skip it; Rails does it on many of them. The
  first translation's timing also varies with Rails' cache (the pages
  case above), so a global port needs a decision on which pass to model.
- 67 family sites: page sub-renderers not yet through the catalogue
  (course home feed pieces, classic modules, legacy rubrics, k5 subject,
  assignments show student/teacher pieces, dashboard invitations, groups
  welcome; see w16-i18n-tail2 buckets), API error translation for
  messages `api::locale::localized` doesn't map ("course locale" x5),
  unavailable-locale validation errors, course create/update locale
  params, and time zone + locale combined guards.
