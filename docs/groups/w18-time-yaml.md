# w18 time-yaml (slot 7)

2026-12-05/06. Log: /scratch/wave18-leftovers/time-yaml/LOG.md. Input: the 137
time and YAML sites in /scratch/w18-briefs/sites/time-yaml.tsv.

`Fallback(` in rust/crates: **7803 → 7751** (−52 net; a few named fallbacks
were added where Rails raises, such as a nil `assessed_at` or a nil
appointment time). rust-port after 008d8d26296, with the other wave 18
workers' commits: 7160.

## What changed
| Commit | What |
|---|---|
| `e511e3806ef` | Shared helpers in `time_parse.rs` and `api/raised.rs` (below). |
| `1a579a16bca` | Users: `model_json` zone, page views, profile token rows, zone names. |
| `c55fd421d46` | Inbox `deleted`, announcements `available_after`, audit start/end. |
| `0d36c63de51` | Account notifications: zone cast, nil `message`, job sender. |
| `84a8ee0e4a2` | Courses, terms, sections, enrollments: zone casts, `StickySisFields`, course audit zone, `default_due_time`. |
| `008d8d26296` | Calendar, appointment groups, files/folders, modules, pages, grading periods, live assessments, blackout dates, pacing. |
| `433344fb303` | YAML sites: eportfolio sections, collaboration data, rubric criteria, dashboard and report prefs. |
| `d31adf12e9d` | Gate scripts: `rust/scripts/time-yaml/` (seed, cases, run.sh). |

**Shared helpers (`time_parse.rs`).** Use these; don't write local parsers.
- `try_parse` / `param_try_parse`: `CanvasTime.try_parse` (`Time.zone.parse`, any error nil) in the request zone.
- `ar_cast` (existing): a zone-aware attribute writer.
- `db_cast`: a string cast by the column type outside an attribute, e.g. `where(deleted_at: ...str)`. `Date._parse` fields read as UTC, nil without a year, nil when `Time.utc` raises. A raw SQL `?` with a string is different: bind it as `$n::text::timestamp` so Postgres parses it, as Rails does.
- `date_cast`: `ActiveModel::Type::Date` (blackout dates, pacing).
- `oj_time`: a TimeWithZone through Oj (`render json: model`, `changes.to_json`). It prints the zone offset; only a UTC zone gives `Z`, so London gives `+00:00`. An explicit `as_json` stays UTC (`JsonTimeInUTC`).
- `tzinfo_name`: `TimeZone[name].tzinfo.name`. It replaces the two 9-entry `tz_to_iana` tables.

`raised::yaml_as_json(v)` is `canvas_core::yaml_json` (`Value::as_json`), which matches Oj's native `to_json`, TimeWithZone included. `raised::yaml_key` is `key_to_s`. The local converters in `dashboard/page_views.rs`, `users/model_json.rs`, `users/profile_settings.rs`, `accounts/reports_misc.rs`, `eportfolios*.rs`, `groups_collab/collab_writes.rs` and `outcomes_rubrics/rubrics_writes.rs` (two of them `yaml_rust2`) are gone.

**Parse sites.** Every param below now casts as Rails does, where before a local ISO-only parser refused other input:
- page views (API and CSV), custom data, the audit APIs, comm messages;
- courses API `starts_before`/`ends_after`, `copy_course`, course update/settings and `default_due_time`;
- terms (and overrides), sections, enrollments;
- account notifications;
- files and folders, modules (API and web), pages `publish_at`/`student_todo_at`;
- calendar events (API and web create/update, child events);
- appointment groups `new_appointments`;
- grading period batch/update, live assessment results, blackout dates, pacing `end_date`;
- eportfolio `user_index` (prints in `Time.zone`), profile settings token rows (in the user's zone).

**Older bugs the new traffic exposed, fixed:**
- `model_json` timestamps in `Time.zone`. `users#update` stays UTC because it calls an explicit `as_json`.
- Page views:
  - the Link header repeats the parsed `start_time`/`end_time`, as Rails' `api_v1_user_page_views_url(url_options)` plus `Api.paginate` do;
  - CSV floats print Ruby-style and `created_at` prints in `Time.zone`;
  - CSV 400s carry `no-store`/`Pragma` (they come before `cancel_cache_buster`).
- `participating_user_ids` in heap order (`ORDER BY ctid`), matching the unordered pluck.
- Account notification update without `message`: Rails assigns nil, so blank/too_short/too_long and a 400. `create_alert`/`broadcast_messages` jobs record `sender_is_class: true` (a self `delay`).
- `StickySisFields` on course update, term update and enrollment insert: changed sticky columns join the sorted stuck set (in the same SQL statement).
- The course audit `start_at`/`conclude_at` change JSON prints in the request zone.

## Gates
Built on `cc01f4ad462` + the diff, gate profile, `/scratch/cargo/w18-time-yaml`.

- **Gate 1** (`rust/scripts/time-yaml/run.sh SET`, slot 7). Admins in UTC, America/Denver, Asia/Kolkata (half hour) and Pacific/Auckland. A New York course and a UTC course. Stamps around the 2026-11-01 fall-back and the 2026-03-08 spring-forward gap. Stored YAML with TimeWithZone, symbols, int/nil keys and HWIA. Logged-out and unauthorized cases in each set.
  - `notes`: 65 of 65.
  - `parse`: 373 of 374. The one is a page-views case where Rails differs from itself (a 403/200 flake).
  - `yaml`: every Rust-served case is identical (eportfolio pages API, close-note JSON and rows, collaboration destroy ×5). The eportfolio entry HTML and `/profile` cases are proxied for unrelated reasons (moderation forms, made-up preference keys), and Rails differs from itself on them.
  - `writes`: every status and body is identical except the 4 profile-settings pages (Rails differs from itself). Remaining row diffs are in "Left".
- **Gate 2** (`both-modes.sh --only "external rust"`, check-suite ids only, 33 files and ~3,000 examples). All pass in both modes except `course_settings_spec`:
  - `:587` (reset student view) is flaky: it passes on rerun;
  - `:812` (link validator, 4 broken links vs 3) fails in rust mode only, but not because of this diff. The validator checks links against the database in the spec process; Rust only queues the job, and w10-courses recorded the same failure.
  - The files: audit (grade change, auth, course), calendar events, pages, wiki pages, users, courses, accounts, enrollments, files, folders, context modules, sections, announcements, account notifications, terms, comm messages, rubrics, appointment groups, eportfolios, conversations, live assessment results, grading periods, collaborations, and the selenium specs for profile, eportfolios, admin tools, pace blackout, course paces modal, collaborations, course settings and course copy.
- **Gate 4** (`gate4.sh`): `ar_cast` mutated to parse in UTC. Gate 1 on course start and section: 18 DIFFs. Every zoneless input differs in the three non-UTC zones; offset, garbage and empty inputs stay identical.
- **Write safety**: `check.py` reports 0 fallbacks after a write.

## Left, and why
- **Blanket zone guards outside this list.** They proxy any non-UTC user or course, so the casts above only run for UTC there: `audit/linked.rs` ("non-UTC user time_zone"), `pages.rs` ("course time zone"), `discussions.rs` ("non-UTC user time zone"). Removing them needs each handler's time output audited.
- **Wiki page versions for a non-UTC user:** Rails dumps TimeWithZone in the user's zone, with key order from the attribute hash, and writes an `asset_user_access` row. Rust writes `Etc/UTC` in column order. This predates the diff and affects any page save.
- **YAML aliases:** prefs with an anchor (`&1`) round-trip without it in `close_notification` (Rust copies aliased values on decode). This predates the diff.
- **Not time related, seen in gate 1:**
  - `Attachment#infer_encoding` is not queued on a file update;
  - a grading-period recompute is queued where Rails' test env runs `delay_if_production` inline;
  - `enrollment_states.lock_version` 0 vs 1 on enrollment create.
- **Deferred family sites:**
  - GraphQL DateTime in non-UTC zones (~16 sites): needs a per-op zone audit.
  - Assignment API invalid-date 400s: depends on Rails' check order.
  - Quiz date setters (raising `Time.zone.parse`, fancy midnight with nanoseconds).
  - Calendar `update_from_series` (`Time.parse` in the system zone).
  - Prefs that aren't a hash (TypeError messages).
  - Course settings that aren't a hash (`SerializationTypeMismatch`).
  - Pacing `start_date` (`Date.parse`).
  - Notification timezone render, and the page-zone sites (assignments show, dashboard stream items).
- **Other copies still to fold in:** `accounts/web_update.rs` has its own `normalize_due_time`, which diverges from Rails. `accounts.rs` `rails_tz_to_iana`, `profile_api.rs` `tz_to_rails_name` and `courses/writes.rs` `yaml_to_json` are more local tables and converters.
