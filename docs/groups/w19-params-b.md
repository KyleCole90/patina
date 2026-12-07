# Wave 19: params-b

Work list: the Left section of w18-params-pages.md.

## Changed

- d560b057e7b, 8a39f3d1e00 (core): `canvas_core::icu_collation` holds ICU 70's own
  collation elements (dumped from the Rails image's libicu 70 by
  `rust/scripts/params-b/icu70/`), with contractions, implicit weights and ICU's
  sort-key writer for Canvas's collator settings (root rules, numeric, tertiary).
  Byte-identical to ICU 70 on about 300k mixed-script strings; only a
  discontiguous contraction answers None. Drops the `icu_collator` crate
  (Cargo.lock changes, left to the coordinator). `security::ruby_decode64` moved
  here from login.rs.
- 963ebb715c8 (web shared):
  - `api::paginate::{json_token_decode, json_token_encode, bookmark_link_header}`:
    `JSONToken` and `Api.paginate`'s Link header for bookmarked collections.
  - `api::format::{browser_like_accept, negotiated_accept}`: Rails ignores a
    browser-like Accept (`..., */*`) unless the request is an XHR.
  - `Param::ar_bool`: ActiveRecord's boolean cast.
  - `Fallback::PARAMETER_MISSING` / `parameter_missing_at`: the web 400 page
    (`shared/errors/400_message`) or `render_xhr_exception`'s JSON, from the
    406 renderer generalized to a status. A 500 raised in a context now answers
    an XHR itself (the page still goes to Rails).
- Areas:
  - b778fe481f8 Bookmarks: user_generated_tokens and logins page by number on one shard
    (path-only links for tokens, per_page unclamped), graded_submissions pages by
    `Plannable::Bookmarker` (`[shard, [graded_at, id]]`), lti bookmarks and
    lti_apps use the shared token and Link helpers.
  - 1e6b614d15d ICU sorts: every ASCII-only sort (calendar, appointment groups, account
    calendars, upcoming events, K5 observers, outcomes list, rubrics, account
    users, manageable courses, GetUserCourses) now uses ICU 70 keys.
    Shared as `routes::calendar::{collation_key, collate_by}`.
    outcomes/list also gets `cache_buster`'s no-cache headers off XHR.
  - 15fd07745c8 Accept: 22 local `wants_json`/Accept copies use `negotiated_accept`.
  - 8e01b4265b8 ar_bool: AGS scores, assignments api_crud and the module writers use
    `Param::ar_bool`.
  - e1f13146671 Missing params: assignments#create and submission_comments#update answer
    ParameterMissing; alerts create/update and blackout `bulk_update` answer
    Rails' NoMethodError 500 with its ErrorReport (`Fallback::nil_method`).
- 250b22d2694 (core tidy), 42b269c6131 (gate 1 harness, `rust/scripts/params-b/`).

## Gates

- Gate 1 (slot 12, HTTP + full public-schema row diff, refused and
  logged-out cases, rebased binary): bookmarks 43/43, missing params 23/23,
  ICU sorts 15/15 (mixed-script users, courses, outcomes, LTI tools; pages
  followed via rel="next"). Rust served all but the non-XHR in-context 500
  pages (Rails by design) and one refusal Rails already answered.
- Accept negotiation: 23/36. A browser-like Accept without XHR now answers as
  the plain-HTML request does at every path. The 13 diffs show with plain HTML
  or JSON Accepts too, so they predate this wave: question_banks and modules
  HTML bodies, missing `cache_buster` headers on question_banks, modules and
  conversations JSON, and Rails' 406 for an HTML Accept over XHR.
- Gate 2 (check-suite ids, rust and external modes): 12 files, 1,055
  examples, 0 failures in both (users, pseudonyms, lti_app, context_modules,
  context_module_items, calendar_events and submission_comments APIs;
  question banks, scheduler, context modules teacher, assignments and account
  rubrics selenium).
- Gate 4: reversing `collate_by`'s order made 8 of the 15 sort cases differ.

## Counts

- `Fallback(` in these commits: 35 removed, 23 added (net -12; 6,903 -> 6,891
  on the base). The added ones are narrower (an ICU sort refuses only a
  discontiguous contraction instead of any non-ASCII name).
- Proxied (proxied-hits.py on cp18-rust and cp18-proxied): no cp18 traffic hit
  any reason these commits touch, so 0 before and 0 after; the sites are
  reached only by the gate 1 cases above.

## Left, and why

- Courses feed with a group membership code: `get_feed_context` sets
  `@current_user` to the membership's user, so the refusal page's layout is that
  user's, in the group's navigation. The feed refusal renderer only knows the
  session user or nobody.
- i32 RangeError in module writes: each site needs Rails probed for where the
  `ActiveModel::RangeError` raises relative to the action's other writes.
- Sorts Rails does in SQL (pg ICU 76, not 70): page/rce, dashboard cards and
  planner courses keep their Postgres rank lookups.
- The ICU sorts use the root collator. Rails uses `I18n.locale`'s; for the 31
  tailored locales (`api::locale::collation`) the order can differ, as it could
  before this wave.
- lti_apps bookmark tokens this port can't read still go to Rails.
- Pre-existing diffs found by gate 1 (above): question_banks/modules HTML and
  the `cache_buster` gaps on JSON endpoints that set `no-store` regardless of
  XHR.
- Cargo.lock: d560b057e7b dropped `icu_collator` from canvas-core; the lock
  file was left for the coordinator.
