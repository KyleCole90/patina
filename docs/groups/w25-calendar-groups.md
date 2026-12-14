# Wave 25: calendar, groups, collaborations, conferences, eportfolios

Owner: calendar-groups (slot 15). Area: `routes/calendar*`,
`routes/groups_collab*`, `routes/eportfolios*`, and all web conference sites.

## Commits

| SHA | Change |
| --- | --- |
| 8e0af3fbdc8 | core: lock icu_collator for tailored collation (Cargo.lock only) |
| 5638d261680 | core: ICU 70 collation for tailored locales |
| 6deb5be5fd1 | calendar: write web conferences from event params |

## Fallback sites

| Directory | Before | After my commits | At 802caa24250 |
| --- | --- | --- | --- |
| calendar | 24 | 16 | 14 |
| groups_collab | 31 | 24 | 22 |
| eportfolios | 0 | 0 | 0 |
| Total | 55 | 40 | 36 |

The last 4 were removed by shell-dashboard (687a8b1fde2, multi-shard ids).

## What was ported

- Tailored-locale collation (sv, cs, de, and so on) through ICU4X
  `icu_collator` 2.4. `canvas_core::icu_collation::compare_in` keeps one
  cached collator per locale. A 9,585-case corpus generated from Ruby
  (`scripts/w25-calendar-groups/icu_corpus.rb`) passes. The groups index now
  sorts with it, so 2 Fallbacks are gone.
- Web conferences written from calendar event params, in both the API and web
  controllers: create, update, section children, child events, and moves
  between contexts. These behaviors match Rails, as confirmed from SQL logs:
  - `attr_readonly :context_id, :context_type`. A move writes only
    `context_code`. The response and invitations use the new context.
  - A child event saves the param's conference but keeps the parent's FK.
  - `after_update :sync_child_events` runs before the after_save callbacks.
    `cache_child_event_ranges!` reloads the parent, so the parent's sync sees
    no saved changes.
  - Series events drop the conference (`find_or_initialize_conference`
    returns nil for a WebConference).
  - In a section context, the update return URL is
    `/courses/<section>/sections/<route id>`.
  - Conference JSON user lists follow Rails' association SQL (ctid order or
    a `users.*` join). Course users need an active enrollment_state.
- Refused calendar form pages now set the conference types env first, as
  Rails does.

Crates added: `icu_collator` 2.4 and `icu_locale_core` 2.4, plus their
dependencies (`icu_collator_data`, `icu_locale_fallback(_data)`,
`utf16_iter`, `write16`).

## Gates

- Gate 1, both servers, HTTP plus full DB row diff, including unauthorized
  and logged-out cases (`scripts/w25-calendar-groups/`):
  - conf: 33/53 identical.
  - wimba: 16/21 identical.
  - lti: 36/53 identical.
  - icu, icu_cs, icu_de: 2/2 identical each.
  - All other cases differ only in random UUID columns, except the accepted
    diffs below.
- Gate 2, both modes, check-suite ids: 0 failures in each mode. That is
  465 examples across calendar_events_api, collaboration_json,
  collaborations_api, conferences_api, calendar2_event_create,
  calendar2_other_calendars, collaborations_form_*, collaborations_*,
  big_blue_button_conference, conference_spec, and groups_pages_student.
  The Rust log showed 2,637 requests served by Rust and 0 proxied.
- Gate 4: the mutant "skip invitations unless moved" produced 10 DIFFs in
  conf_api. It was reverted.

### Accepted diffs

- The `users` array order for a conference in another context (3 cases).
  Rails' order depends on physical row order and the hash-join plan, and it
  changes between Rails runs too.
- The order of group and section user maps on the conferences index. This
  also changes between Rails runs.

## What is left (36 sites)

| Site | Why | Owner |
| --- | --- | --- |
| ADHOC override deletes (categories x2, groups x1) | Override cascade | courses-writes |
| LTI content items (collab_writes 181/313/1066, collab_conf_html 490) | LTI deep linking | lti |
| groups#show non-English stream items | Shared stream item rendering | shell / courses-home |
| Google Drive (collab_update x6, collab_writes x4) | Needs a fake Google API to gate | open |
| collab_update 80 web update, collab_writes 340 external document update | Non-API and external-tool paths | open |
| Assignment due_at via calendar (x2) | Rails runs Assignment#update directly on deleted and sub-assignments | assignments |
| json.rs invariant guards (x7) | Rows the loader always provides; these never fire | keep |
| feed.rs html_to_text, tz.rs unknown zone | Error guards | keep |
| Conference notice title containing `\` (pages.rs) | Needs Rails `mt()`: markdown_escape, h, Redcarpet XHTML. The redcarpet crate now exists, so this is a candidate for wave 26 | open |
| Form `web_conference` param (pages.rs) | Rare form path | open |
| Series event conference update | Rails rebuilds the conference per series event | open |
| Duplicates with a conference | Rails builds one conference per duplicate and replaces user_settings | open |
| Conference attached in an account context | No course or group context to sync | open |
