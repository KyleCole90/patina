# Wave 8: users-accounts (slot 11)

Timebox ~2h, one target finished. No leftovers (tree clean).

## Done
- `manageable_courses with query filter` (26 at cp7) -> `920511e3b7f`.
  Ports `User#manageable_courses_by_query`: `name_like` is
  `coalesced_wildcard` over name, sis_source_id and course_code (Rails
  wildcard escaping), OR `id = query.to_i`. `course[name]` wins over `term`
  even when empty, as in Rails. Over 50 matches still falls back, because
  Rails applies `LIMIT 50` after an ICU-collated ORDER BY.
  `db::manageable_courses` is unchanged; `manageable_courses_matching` is new.

## Gates
1. `rust/scripts/users-accounts/run.sh`: 44/44 identical. Adds 10 search
   cases (underscore and `%` escaping, numeric id, empty `course[name]`,
   concluded) and a refused student request (403 in both).
2. `both-modes.sh --only "external rust"`, the 14 check-suite ids in
   module_direct_share_import and assignments_direct_share_import:
   14/14 pass in both modes.
3. In the gate 2 run, all 23 `manageable_courses` requests were
   served="rust", with 0 fallbacks.

## Left (largest first)
- unregistered `POST /accounts/:id` (71, accounts#update form),
  `GET /profile/settings` (70), `update_api specialized settings` (34),
  `html_message needs CanvasSanitize` (33).
- `grades with grading periods` (32): needs `GradingPeriod.for`,
  per-period scores and the `shared/grading_periods_selector` partial.
- `accounts#settings site_admin` (30), theme editor (32).
- `manageable_courses verbose datetime formatting` (6, and now also hit by
  searches that match dated courses). The format is
  `"%b %-d, %Y at %-l[:%M]%P"` in the user's zone, or the root account's
  default zone. Resolving that zone needs `calendar/tz.rs` (pub(crate)),
  and a non-en locale changes the format.

## Security
Authorization is unchanged: the `:manage` check on the target user and the
per-course `read_as_admin`+`read` (or granular manage) filter both run
before and after the new query. The refused request matched Rails.
