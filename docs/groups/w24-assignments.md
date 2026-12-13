# Wave 24: assignments

Area: `rust/crates/web/src/routes/assignments*`.

## Counts

- `Fallback(` in the area: 140 before (dbbdce41e99), 127 after.
  13 sites removed.
- Proxied: 0 in and out of the check suite before (cp23) and
  after. Gate 1 on 46 new cases: 46/46 identical, all from Rust.

## Changed (39e37c6a762)

- Show, edit and new pages render in a locale. The submit form,
  sidebar downloads, dates, crumbs and the teacher submit button
  now use the keys of each Rails partial.
- Enhanced edit/new: the layout default title, `rce_js_env`, and
  the `add_crumb_on_new_quizzes` crumbs.
- Kaltura media recording form ported (2 sites).
- ajax-loader uses `path_to_asset`. Non-HTML show runs
  `career_redirect`. Removed two horizon checks on a flag that
  doesn't exist.
- Edit fills `ASSET_PROCESSORS` (`info_for_display`) and no
  longer falls back for turnitin or vericite.
- English diffs the gate found: sidebar graded counts
  (`Submission#graded?`), moderator order (Rails' DISTINCT
  query), env key order, and a newline after the submit partial.

Gates:
- Gate 1: rust/scripts/w24-assignments/run.sh locale_pages,
  46/46.
- Gate 2, both modes, on 10 assignment selenium specs (355
  examples): no Rust-only failures. The 8 failures fail the
  same way in both modes: frozen x2, default tool, kaltura
  stub x3, media comment, external tool :179.
- Gate 4: the "Create new" crumb mutation fails the 2 enhanced
  new cases.

## Left (127 sites)

Mine, still to do:
- Write paths: update/create edge cases (linked quiz, topic and
  page sync, regrades, closed grading periods, broadcasts),
  destroy cascades and rubric associations, duplicate
  sub-assignments, and learning_object_dates checkpoints.
- Show: the rubric partial in a locale (rubric_full.html is
  untranslated), the student view in a locale, turnitin and
  vericite, and the external_tool quiz_lti pieces.

Other owners:
- Horizon courses fall back in `CourseShell::load` (page shell).
- LTI2 `tool_settings_tool` lookups (lti).
- Validation fallbacks in discussions and graphql
  `sync_overrides` (discussions, graphql).
