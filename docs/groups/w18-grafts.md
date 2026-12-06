# w18 grafts (slot 13)

Grafted from `pilot-gemini` (8373a03d7b5, the losing w17 pilot) the pieces
listed in `w17-pilot-opus.md` under "Worth grafting later". Each was ported
from Rails again, not copied: the pilot's gate claims were not trusted.
`pilot-gemini` is deleted.

## What changed

| SHA | What |
|---|---|
| dd179096055 | `Fallback::UNKNOWN_FORMAT` and `page::error_pages::render_not_acceptable`: Rails' 406 (`ActionController::UnknownFormat`, rendered as the 500_message page in the action's layout, `last_error_id` cleared, no ErrorReport). XHR gets the JSON 406. `api::format::api_id` / `api_segment` split ids as `ApiRouteSet::V1` does |
| 3cae04d45f9 | `pilot-format/diff.py` dumps the `public` schema only |
| 830de985f53 | `users/:id/page_views` HTML (including no Accept) → 406 page |
| 3d42994d032 | `submissions#audit_events` HTML formats (also a browser-like Accept) → 406 page |
| 60ab25ddc4c | `feeds/eportfolios/:id.<fmt>`: a non-atom suffix → 406 page; a missing id 404s; no suffix is a routing 404 |
| e13b917720e | `groups#new` (course and account): no template, so a browser GET is the 406 (`MissingExactTemplate`) page |
| b646840e2f9 | grading periods / standards API ids go through `api_id`: `1.json.json` is a routing 404 before auth; `find` vs `find_by` casting of `1.xml` as in Rails. Dropped the local dot fallbacks there |
| c707ca745fe | `discussion_topics#show` (course and group) with a non-HTML suffix → 406 page after the read-state writes, without logging the access. Stream item read state uses `asset_type` `DiscussionTopic` for announcements too (Rails stores the base class) |
| 2a3453d5e4f | `rust/scripts/grafts/`: gate 1 seeds and cases |

Measured facts the pilot and its judges had wrong: `1.json.json` is a
routing 404 (not id 1); a non-final segment ending `.json` is no route.

## Gates

- Gate 1, rerun on HEAD 3593b2fa201 before landing (`rust/scripts/grafts/run.sh <set>`, HTTP + full DB row diff, logged
  out, unauthorized, xhr and format twins):
  - api_ids 72/75. The 3 non-identical are grading_periods admin-delete
    (no suffix, `.json`, `.xml`): Rust-only delayed_jobs rows and
    submissions `updated_at`. The plain no-suffix case shows it too, so it
    predates this work (delete handler).
  - extras 61/85. All 24 are proxied private-feed 500s; only the proxy's
    X-Forwarded-For in `error_reports` differs.
  - discussions 64/65. The one is the no-suffix announcement HTML page:
    `asset_user_accesses.asset_code` `discussion_topic_3` (Rails) vs
    `announcement_3` (Rust). Pre-existing HTML path; the 406 path logs none.
- Gate 2 (both modes, check-suite ids): grading_standards_api 37/37,
  grading_periods_api 5/5, eportfolios_api 29/29, grading_periods_course
  4/4, grading_standards_mgp 11/11, announcement_permission 27/27,
  groups_pages_teacher 43/43, discussion_topic_show 34/35 in rust mode.
  The failing example (`:210`, reply to a group announcement) also fails
  with this change to `group_show.rs` reverted, so it predates it: the
  reply mutation is never sent.
- Gate 4: rendering the 406 page with status 200 took extras from 61 to
  42 identical (every 406 case).
- `write-safety/check.py`: 0 fallbacks after a write.

## Fallback( counts (touched files)

238 before (3593b2fa201), 247 after (c707ca745fe). The rise is narrower
fallbacks replacing broader ones: discussions#show used to proxy every
non-HTML suffix up front (pages.rs 61 -> 66, group_show.rs 21 -> 25), and
now serves the 406 itself, proxying only the logged-out, embed,
unauthorized, not-found and unreadable cases. `render_not_acceptable`
proxies the session states it can't render (page_state, require_terms,
text format, non-en locale): error_pages.rs 8 -> 11. The other routes went
down by one each.

## Left

- `routes/discussions/state.rs` mark-read paths (~lines 66, 184, 253) still
  write stream item read state with `asset_type` `Announcement`; Rails uses
  `DiscussionTopic`. Not fixed: no gate case reaches them here.
- `asset_code` for announcement HTML show (`announcement_N` vs Rails
  `discussion_topic_N`).
- grading_periods admin-delete: Rust queues delayed_jobs and touches
  submissions that Rails does not.
- `discussion_topic_show_spec.rb:210` fails in rust mode (above).
- Many routes still strip `.json` locally instead of using `api_id`; only
  grading_config migrated.
- grading standards web routes keep `find_by_param`'s dot fallback.
- `pilot-format/diff.py` callers in other workers' copies: dumping a slot DB
  without `--schema=public` reads the 55GB snapshot schemas (this worker's
  gate unit was OOM-killed at 88GB before the fix).
