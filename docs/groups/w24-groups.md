# Wave 24: groups, collaborations, conferences, eportfolios, accessibility

Area: `routes/groups_collab*`, `routes/eportfolios*`, `routes/accessibility*`.

## Counts

| | dbbdce41e99 | after |
|---|---|---|
| `Fallback(` sites in the area | 74 | 39 |
| Proxied in gate 1 (52 cases) | — | 0 |
| Proxied in check suite (cp23) | 0 | 0 |

## Changes

Code commit: 94c275d0339.

- BigBlueButton: the API index preloads recordings in chunks of 50, as
  `preload_recordings` does. `for_user` and calendar event JSON fetch each
  conference's recordings. `end_meeting` and recordings are served.
- Wimba (new `wimba.rs`): the HTTP API session (NoOp login cookie), with
  `createClass`, users, auth tokens and status. Join, admin settings and
  archive URLs are served. The conference's status check shares the
  session that then lists archives.
- LTI conferences: create and update validate `lti_settings` through
  `Lti::ToolFinder.from_id` rules (`conference_selection` placement,
  context chain, LTI 1.3 context controls). Join reproduces Rails'
  ArgumentError: an error report, a flash and a redirect.
- Unknown `type` values raise `ActiveRecord::SubclassNotFound`, as STI does.
- Group categories: the sync assign in an account context reproduces Rails'
  `MissingAttributeError` (partial User rows). The first group's members are
  inserted, the progress fails, and the request returns a 500
  (`group_by` for nil). By-section results and recomputes are also served.
- `conferences#show` answers JSON itself (no `respond_to`). The page router
  lets it through, and its 404 and 401 pages are JSON.
- A membership update with no change keeps `updated_at`. A differentiation
  tag bulk add answers `head` with `application/json`.
- Conference JSON: `has_calendar_event`, the float `duration` in the page's
  ENV, and participants in heap order (Rails plucks with no ORDER BY).
  `update` lists newly built participants first.

## Gates

- Gate 1: `set_dues.py` 17/17 and `set_conf.py` 35/35, all served by
  Rust, with HTTP and full DB row diffs. A fake BBB server (HTTPS) and a
  fake Wimba server (HTTP) ran on a private docker network, and the
  outbound calls were compared too.
- Gate 2 (12 check-suite files, slot 14): the rust mode passed all 647
  examples. The external mode failed 52 selenium examples and 3 in
  `groups_api_spec`. Slot 14's Rails server ran the dev JS build, which
  selenium can't use, so those failures don't involve Rust code.
- Gate 4: disabling the account-assign raise made "assign sub-account
  category" differ (status 500 vs 200, plus jobs and touches).

## Left (39 sites), by owner

- Assignments: destroying a group or category that has active assignment
  overrides (`groups.rs` 1707, `categories.rs` 1724/1904).
- Google Drive collaborations (12 sites): needs the Google API and
  service config.
- LTI: the collaboration content-item flows (`collab_writes` 181/313/1066,
  `collab_conf_html` 490). The conference index's LTI tools
  (`collab_conf_html` 1499) need a shared sorted ContextToolFinder.
- Calendar: conferences built from calendar event params (`conf_writes`,
  5 sites). These cover `lti_settings`, a conference from another context,
  plugin and type changes, and non-course contexts.
- Sharding: `collab_conf` 852 and `groups` 234 (multi-shard).
- i18n/core: ICU collation in tailored locales (`pages` 616/621), and the
  markdown conference title (`pages` 2030).
- Dashboard: stream items in non-English locales (`pages` 1009).
- a11y crate parity: 6 `Unsupported` sites in `accessibility`.
- Courses: syllabus versioning (`accessibility` 1012).
- Discussions: the graded discussion fix (`accessibility` 1021).
