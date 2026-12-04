# w16 timeparse-a (slot 11)

2026-12-03 to 2026-12-04. Log: /scratch/wave16-leftovers/timeparse-a/LOG.md.

**`Fallback(` sites matching `Time.zone|time zone|timezone|time parse|parse time`
in rust/crates: 97 at `81a20ae83fb`, 87 at `21118c65fc0`.** Other workers added
some in between, so the areas below removed more than the net 10. Feeds removed 8
and timetables 3. The assignments API went from 4 sites to 3.

## What changed
- `ad08d7d38f9` (shared) `web/src/time_parse.rs`: `Date._parse` from date
  3.5.1's date_parse.c (non-tight) and `ActiveSupport::TimeZone#parse` /
  `parts_to_time`, with DST gap and overlap handling and Time.new's validation
  errors. `request_zone` is `set_time_zone` (the user's zone, the real user's
  zone for a fake student, else the root default, UTC in the test harness).
  `zone_parse`, `ar_cast` (the attribute cast) and `account_zone` are the
  others. Corpus: 1160 cases over 8 zones from rails runner
  (`rust/scripts/timeparse/corpus.rb`), all matching. A changed answer fails
  the test. `serializers::account::utc_default_time_zone()` getter added.
- `3b22eab2d98` (shared) `after_write::note_no_context`: an ErrorReport for a
  controller without `get_context` has no `t=`/`i=` meta.
- `822c298d594` cc bulk reports (bounced/unconfirmed): `after`/`before` parsed in
  Time.zone, raising Rails' ArgumentError 500 + ErrorReport. Times are
  rendered in the zone.
- `1f3d166e3fe` calendar `set_course_timetable` in any Time.zone. The
  timetable YAML has Psych anchors and TWZ values. Job events are TWZ in the
  course zone, with sender `Other`.
- `bcec339b5d9` all eight Atom feeds in any Time.zone. Conversation messages
  stay in UTC, as Rails does. Also fixed: the announcements feed's no-store
  headers and the users feed entry order. `FeedTopicRow.position` was added to
  the shared feed query.
- `21118c65fc0` assignments API create/update:
  - `Api::ISO8601_REGEX` plus `Time.zone.parse`. Create used to read an
    offset-less date as UTC.
  - Update computes fancy midnight, `infer_all_day` (in the
    `time_zone_edited` zone), `time_zone_edited` and the version in
    Time.zone.
  - Also fixed, in UTC too: versions record the in-memory nanoseconds, and
    an update that changes no column leaves `updated_at` alone (the shared
    `update_assignment` SQL).
  - New shared helpers in `routes/assignments.rs`: `assignment_zone`,
    `parse_api_time`, `fancy_midnight_mem`, `micros`. Also
    `db::assignments_store::assignment_time_zone_edited`.
- Gate harness `rust/scripts/timeparse/`:
  - `run.sh <set> <seed>` and `diff.py` compare HTTP plus a full public-schema
    DB diff, with a Counter multiset.
  - They mask request-time stamps, ErrorReport per-process fields, UUIDs,
    `secure_params` and the submission clock.
  - Case sets `cc`, `tt`, `feeds`, `asg` live in `cases.py`, with one
    `seed_*.rb` per set.

## Gates (outputs in the leftovers dir)
| area | gate 1 | gate 2 | gate 4 (UTC forced) |
|---|---|---|---|
| cc reports | 79/79, all Rust | comm_channels_api_spec: same 3 failures in both modes | every tz case fails |
| timetables | 64/64, all Rust | calendar_events_api_spec: Rust's 7 failures are a subset of external's 10 | 36/36 non-UTC fail |
| feeds | 48/48, all Rust | discussion_topics_api_spec: same 1 failure in both modes. announcements_index_v2: 0/0 | 32/32 non-UTC fail |
| assignments API | 108/108, 92 Rust, 16 Rails | check-suite examples of assignment_edit, batch_edit_dates, create_edit_assign_to and assignment_overrides: same results in both modes | 21 per non-UTC setup, 0 for UTC |

Notes on the gates:
- The 16 assignment cases Rails serves are a bare date or junk string, which
  Rails rejects with a 400.
- assignments_api_spec is all-pending (`specs_require_sharding`), so it
  can't gate anything.
- assignment_edit_spec.rb:888 (peer review date fields render) is flaky on
  Rust: it failed 1 of 2 reruns.

## Known diffs, not fixed
- Rust's ErrorReport has a `session_id` that Rails' lacks (ctx.rs, shared). It
  is masked in the gate.
- Unauthorized `.csv` cc reports: Rails answers 401 text, Rust 403 json. This
  was already the case before.
- The timetable job's `Sender::Other` mirrors test-env Rails; production may
  differ.

## What's left (87) and why
Most of the remaining sites are not missing parsing. They guard code that
renders or computes in UTC until someone checks it against a non-UTC zone.
Each one needs its own audit and gate, so this report does not attempt them
in bulk. By kind:
- Page shell and context (`page/shell.rs` 3, `page/context.rs` 4): these
  gate every HTML page's `allow_tz` opt-in. Lifting them means auditing each
  page's rendered times, which is the largest piece left.
- Writes that read date strings, which are now easy with `parse_api_time` or
  `time_parse::zone_parse`:
  - override create/update/batch_update (3);
  - date_details/checkpoint_dates (3);
  - assignments#create web (1);
  - AGS line item create;
  - GraphQL CreateDiscussionTopic;
  - gradebook_csvs#create;
  - course create/update short names.

  These are the next candidates.
- Read pages and JSON, which need zone-aware rendering checks rather than
  parsing:
  - assignments#show;
  - users#show and roster_user;
  - quizzes take/history;
  - question banks;
  - eportfolios;
  - stream items;
  - course settings/home;
  - GraphQL reads.
- `calendar broadcast time zone` (6): the broadcast message bodies format times
  in the zone.
- `calendar/tz.rs` (2): invalid or unknown zone names. Rails treats these as
  unset, and these stay as guards.
