# w19 time-c: time zone leftovers

Worker time-c (slot 10). Work list: the Left sections of w18-time-yaml.md and
w17-timeparse-b.md. Gate scripts: rust/scripts/time-c/ (`run.sh SET`, sets
audit, locks, zones, notify, discussions; `gate2.sh`).

Zones gated: Asia/Kolkata (+05:30), Pacific/Auckland (DST, New Year boundary),
America/Denver (DST end on 2026-11-01), plus stored aliases (Asia/Calcutta),
an unknown stored zone and UTC.

## What changed

SHAs are listed under Commits.

- **time_parse** (shared): `to_local` scopes the serializers to Time.zone
  through `locked_for::in_zone`; `twz_to_s` is TimeWithZone#to_s;
  `rails_zone_exists` follows TZInfo's zoneinfo source (no posix/, right/,
  case-sensitive, untrimmed); `rails_zone_name` is the time_zone_attribute
  reader. `tzinfo_name` now gives the mapped IANA name for a Rails name and
  the name as given for any other TZInfo zone (GMT, Zulu, Asia/Calcutta keep
  their own, as Rails prints them); before, GMT fell back.
- **audit**: bookmarks are written with `created_at.to_s` in Time.zone and
  parsed back there, as the EventStream bookmarker does; the zone guards in
  linked.rs are gone.
- **pages, assignments**: lock explanations print in Time.zone, not UTC.
  This removes the course-zone guard in pages.rs and the user-zone guards in
  pages HTML. The assignment serializer keeps its course-zone guard only for
  callers that give no zone.
- **discussions**: reads scope lock text to Time.zone; announcements'
  start/end dates parse in Time.zone with Rails' DATE and ISO8601 regexes.
  The zone guard stays for create, duplicate and update.
- **accounts**: `rails_tz_to_iana` and its tables are gone. The web update:
  - stores `TimeZone[s]&.name`, so an unknown zone gives nil and no longer
    falls back;
  - prints `as_json` times in the user's zone;
  - sends the `cache_buster` no-cache headers on a non-XHR answer;
  - reuses the courses `normalize_due_time`;
  - queues `Account.invalidate_inherited_caches` when an inheritable setting
    or quota changes;
  - leaves `updated_at` alone on a no-op save, as ActiveRecord does.

  The last two were missing for every setting, not only `default_due_time`.
- **users**: `tz_to_rails_name` is replaced by the shared reader and writer.
- **notifications**: calendar event, appointment group and conference
  broadcasts render each delivery in its recipient's zone (`Zones`), as
  Message#parse! does. Before, they fell back unless every recipient
  rendered in UTC. `notify_store::renders_in_utc` is now unused; I left it
  because notify-c may want it.
- **page header**: the history nav item gets Rails' space before the class
  conditional.
- **spec**: wiki_pages_spec's infinite-scroll examples now wait for the
  rows. Before, they counted them before the next page had rendered, and
  failed once in rust mode.

## Counts

- `Fallback(` in rust/crates: 6914 before, 6900 after. Most of the removed
  guards returned through helpers, not literals: the 6 `renders_in_utc`
  sites, `utc_course_only` and the page zone checks.
- Proxied (proxied-hits.py on cp18-rust and cp18-proxied): none of these
  sites were hit by check-suite traffic, so the count is 0 before and 0
  after. The zone reasons that were hit belong to sites I left (see Left):
  `page formats times in UTC` (2), `stored yaml TimeWithZone as json` (2) and
  `assignments#show non-UTC user time zone` (1).

## Gates

- Gate 1 (slot 10, both servers, full DB row diff):
  - audit: 72/72 identical, all 72 cases [rust];
  - locks: 119/119 identical, 114 [rust] and 5 [proxy] (logged out and other
    routes);
  - zones: 102/102 identical, 84 [rust] and 18 [proxy] (profile HTML);
  - notify: 5/5 identical, all [rust];
  - discussions: 98/98 identical, all [rust].

  Each set covers zoned, UTC and unknown-zone users, plus unauthorized and
  logged-out cases.
- Gate 2: 23 spec files (audit, wiki pages, pages, accounts, users,
  profiles, announcements, discussion topics, calendar events, appointment
  groups, conferences, assignment groups APIs; admin tools, account
  settings, wiki, group pages, profile, time zone lists, announcements,
  scheduler and assignments selenium specs). All pass in both modes. The one
  rust-mode failure was the wiki scroll race above. That spec now passes
  twice in each mode.
- Gate 4: a mutation that makes `time_parse::to_local` the identity fails
  40 of 119 locks cases.
- The serializers unit test (`locked_for`) was queued for a build slot and
  stopped at its time limit before it ran. Gate 1 locks covers the same
  behavior against Rails.

## Left, and why

- **assignments#show HTML** (about 20 UTC-printing sites in pages.rs, which
  include `assignments#show non-UTC user time zone`, hit once in cp18). Each
  date on the page needs its own Rails format, which is a port of its own.
- **pacing start_date**: the course pace due-date calculator works in the
  course zone with skip-weekend and blackout rules. It needs its own gate
  against CoursePace.
- **dashboard stream items HTML** and **discussions/entry_create**: both
  render stream item YAML that holds TimeWithZone values (`stored yaml
  TimeWithZone as json`, hit twice in cp18). That needs canvas_core::yaml to
  load ActiveSupport::TimeWithZone, which is shared YAML work.
- **discussion group HTML pages**: these go through the same shell as
  `page formats times in UTC` (shell.rs, hit twice). The shell's localized
  dates need the page-wide zone, which is html-b's area.
- **discussion create/duplicate/update in a non-UTC zone**: these keep their
  guards. Their writes stamp dates that Rails parses with
  `Time.zone.parse` in several model callbacks, and those callbacks were not
  gated here.
- **courses/writes YAML-to-JSON**: the site is reached after the write, so
  making it fallible changes the post-write signatures of several course
  writes. It belongs with the courses owner.
- **quizzes in non-UTC zones**, **calendar update_from_series**,
  **preferences not stored as hashes**, **GraphQL zone sites** and **invalid
  assignment dates**: not reached in this wave. Each needs its own Rails
  read and gate. The audit, locks, accounts and notifications work came
  first because it removed whole guards on hot paths.
- **K5 enablement in the account web update**: Rails' K5::EnablementService
  saves the account before the main update, so the invalidation job's keys
  can differ from Rust's single save when K5 settings change together with
  other inheritable settings. Not gated.

## Commits

- 848f798b41e time_parse: zone helpers for lock text and names
- 6b17e186e39 audit: bookmarks in Time.zone, drop the zone guard
- e63dc144f8b pages: lock explanations in the user's zone
- 67c4997a6e7 assignments: lock text in the user's zone
- 3b0e894fac7 discussions: zone-aware reads and announcement dates
- ca466a9ffda accounts: zones via TZInfo, inherited cache job
- fdffb5a1975 users: zone names via the shared time_parse helpers
- de686300b5d notifications: render each message in its user's zone
- f88c9a0e354 time-c: gate scripts for the zone work
- b09076a890d page: space before the history nav item's class
- b49b56df05c wiki spec: wait for the next page of links
