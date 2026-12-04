# w16 shard-lookups

Slot 4. 2026-12-03 to 12-04. Log: /scratch/wave16-leftovers/shard-lookups/LOG.md.

**Fallback( sites matching shard / sis id / id format / non-numeric id: 232 -> 193.
`Fallback("cross-shard id")`: 38 -> 3. All of rust/crates: 9086 -> 9049.**

## Rails, probed (one shard, `switchman_shards` empty)
- `api_find`: only `ID_REGEX` digits are ids. `0~4`, `1~4`, `10000000000004` and a
  20-digit id are RecordNotFound. A 19-digit id past i64 raises (500 + ErrorReport).
- Plain `find`/`where(id:)`: `0~4` is 4; `1~4` and `10000000000004` match no row.
- An ambiguous SIS id resolves to the lowest id (`.first` orders by primary key).

## What changed
- `e228b71fdc8` shared: `api::find` follows `Api.sis_parse_id` exactly (hex, sis_/lti_,
  ID_REGEX, uuid, Ruby strip). Course and user lookups no longer fall back on cross-shard,
  ambiguous, non-numeric or unknown-column ids. New `account_id`/`group_id` with SIS
  lookups (`db::api_find::sis_id_by`) and `self`; user `lti_user_id` (past LTI ids).
  Eight `plain_id` callers (courses, accounts page, groups_collab::before) moved to them.
- `9ab293a5062`: courses#user checks `read_roster` before the user lookup (outsider 403);
  the modules index Link uses the course id. Gate 1 harness `rust/scripts/shard-lookups`.
- `f98a2831b29`: 33 route-local id helpers return the full id for another shard (the lookup
  404s, as in Rails) instead of falling back. files#show pages send open_limited_cors.

## Gates (release build, slot 4)
- Gate 1: `api` 381/394, `pages` 107/108, `helpers` 373/396, every id form × authorized,
  refused, logged out. Remaining diffs are not from these changes (same with a plain id):
  - `accounts::resolve_account` (`/api/v1/accounts/:id/courses`: `0~4`, `self`, sis) and
    admin user tabs (`past_global_announcements` missing).
  - `0~n` in route helpers that Rails reaches through `api_find` (grading_periods,
    developer_keys, features, communication_channels, profile, avatars, group_categories,
    groups users, `/users/0~1`, quiz page body): Rust reads `0~n` as n.
  - pages: groups#show, where Rails differs from itself.
- Gate 2 (check-suite ids, external vs rust): all OK. courses_api 427, tabs_api 30,
  context_modules_api 98, groups_api 117, feature_flags 17, grading_periods 5,
  communication_channels 21, user_profiles 12, quizzes_api 109, discussion_topics 245,
  enrollments 221, developer_keys 13, eportfolios 29, grade_change_audit 39, wiki_pages 55,
  selenium files_v2/files 54.
- Gate 4 (`/scratch/cargo/shard-lookups-g4`, SIS course lookup forced to not found): api
  drops to 351/394 (course show, modules, tabs by SIS, hex, integration, lti, uuid).
- write-safety check.py: 0.

## Left, and why
- 19-digit ids past i64 still go to Rails: Rails answers 500 + ErrorReport (RangeError).
- files and pacing keep the cross-shard fallback: the missing-file 404 page lacks the
  course nav, and logged-out pacing answers 404 where Rails says 401, for any id.
- The `0~n` gap above: those helpers also serve plain `find` lookups where `0~n` is valid,
  so each needs its own split. `account context by special id` (default, site_admin).
- multi-shard environment, jobs2 shard, user merge across shards, session_token and LTI
  developer-key shard checks: they need a real second shard, which the test setup lacks.
- planner `context_codes` and the write paths (course_template_id, term_id,
  assignment_group_id, by_teachers) keep their cross-shard fallbacks.
