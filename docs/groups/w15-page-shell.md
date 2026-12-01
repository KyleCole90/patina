# Wave 15: page-shell (slot 4)

Seven commits move 18 cp14 proxied requests to Rust: user and course time zones on the pages that render them, courses under another root account, global announcements, a corrupt SAML POST, and LTI 1.3 tool filtering.
Gate scripts: `rust/scripts/page-shell/w15_{user_tz,asg_tz,lti_next}_diff.py`.

## Commits (cp14 requests)
- `c43af3a87e1` `page: opt-in user and course time zones` (shared layer): `Shell::load_k5_observed_tz`, `Shell::zone()`, `LoadOpts.time_zone` (sets `ENV.CONTEXT_TIMEZONE` to the course's zone), `env_helpers::iso8601_in` / `localize_times`. Defaults unchanged.
- `fab38e5bd49` `pages: time zones, other-root courses, announcements` (13): `user locale, time zone or pronouns` 4 (dashboard planner prefetch days in the user's zone and `OBSERVED_USERS_LIST` offsets; wiki page `WIKI_PAGE` offsets; syllabus mini calendar), `course state or root` 6 (settings, roster, link validator, external_content success read the course's root where Rails does), `course time zone` 2 (settings, calendar event form), `global announcements to render` 1 (`/account_notifications`, `@for_display` partials in pages of 5). Settings markup now matches the view (option attribute order, IANA zone selection, escaped grading-standard textarea, `title= "` and unquoted due time); link validator and roster 401 omit the head consent script (`js_env_from_view`); syllabus uses `deferred_js_bundles` and shows "View as Student".
- `083f59e2b1c` `login: corrupt SAML message answers 400` (1, unregistered `POST /login/saml`): a `SAMLResponse` that can't be XML answers `SAML2::CorruptMessage` (400 text/plain, no ErrorReport row); anything that may be XML goes to Rails.
- `b2315bb7321` `page: localize_all_times` (shared) and `7347802e3a1` `assignments: new, edit and show in user time zones` (3): `ENV.ASSIGNMENT`, `VALID_DATE_RANGE`, `SECTION_LIST`, overrides and the other Time-built values in `Time.zone`; show keeps slot 2's date guards.
- `efa480ce840` `page: display hashes with lti_registrations_next` (shared) and `b38f7ad4fc5` `assignments: edit filters 1.3 tools like Rails` (1, `LTI 1.3 display tool without an available context control`).

## Gates
- **G1**: user_tz 52/52 (dashboard in 6 zones incl. Samoa/Hawaii, wiki, syllabus, settings/roster/link validator/external_content in other roots and zones, calendar event form, announcements, 6 SAML bodies), asg_tz 24/24, lti_next 9/9 (flag on, no controls, flag off). Allowed difference: attribute order inside a tag (normalized in the script; the settings form now matches anyway).
- **G2** (check-suite ids, both modes): planner 45+10, wiki 32, content migrations 9+8+20+18, people 75, calendar2 event create 42, course settings 54, syllabus 5+9, global announcements 2, apis/auth 34, dashboard 36, assignments 118, assignments_external_tool 10: all pass external. Rust: all pass except course_settings, which fails 4 or 5 examples per run on `fixDialogButtons is not a function`: the plugin is installed by an async import after `canvasReadyStateChange`, and the settings bundle can run first when the server answers fast. cp14 failed 4 different examples the same way, and the failing set changes run to run (reruns: 0 then 2 of 4). `:587` failed once and passed 3/3 on rerun.
- **G3**: in the rust runs, 0 fallbacks for any reason above; `/`, wiki pages, settings, roster, link validator, external_content success, calendar event form, syllabus, `/account_notifications`, assignments new/edit/show all served by Rust.
- **G4**: dropping the announcement subject on `/account_notifications` fails `global_announcements_spec.rb:40`. Reverted.

## Left, with reasons
- Blockers: user `es` locale on `/profile/settings` (1), en-GB root (`root locale…` 1 page), `login/canvas non-en locale` (1): Rails i18n catalogue. CAS (2) validates against an external server; `/login/otp` (4) is 500 on Rails. `SNS push` (3): AWS SNS. `remember_me` (1): needs bcrypt, a new dependency. The `fixDialogButtons` flake: a spec relying on Rails being slow.
- Other areas: `non-form request body` (5) are file parts the discussion and submission handlers must store (slots 6/8); `non-HTML format` (4) is files#show; `page without a login` (4) is originality reports (slot 8, LTI JWT) and an anonymous discussion (slot 6); `masquerading` (1) is collaborations#show's flash redirect (slot 6, next to `become_user_id`); `no site admin` (3) is slot 7's.
- `root account locale` (3 JSON) and `course locale` (3): success JSON is locale-free, but admitting it means changing `english()` / `english_context` deep in slots 6/7's call paths, and for assignment create/update proving no translated text before the write.

| Cost | |
|---|---|
| Wall clock | 2026-11-30 21:21 to 2026-12-01 01:45 UTC |
| Rust lines | +369 / -61 in crates, +515 gate scripts, 0 deps |
| Shared-layer changes | `page/shell.rs`, `page/context.rs`, `page/env.rs`, `page/env_helpers.rs`, `page/rce.rs` (all additive). Handlers owned by others: dashboard, pages/html, calendar/pages, assignments/pages and web_actions, courses/settings_html and html, profile. |
| Slowed by | 14 to 16 min release builds (10 of them); HEAD moved twice during gates, so two patch rebases. |
