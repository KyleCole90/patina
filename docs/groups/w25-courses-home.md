# Wave 25: courses home, tabs, roster user, invitations, settings

Area: `routes/courses.rs` and every `routes/courses/*.rs` file except
`writes.rs` and `extra_actions.rs`.

## Counts

- `Fallback(` in the area: 99 at c920e64973f (cp24), 64 after: -34 here,
  -1 in misc.rs from another worker. By file: tabs.rs 15 -> 1,
  roster_user.rs 14 -> 5, settings_html.rs 5 -> 1, home_html.rs 31 -> 29,
  show_index.rs 4 -> 2, invitation.rs 6 -> 5, settings.rs 2 -> 1,
  w16_routes.rs 1 -> 0.
- New, narrower sites: `courses#show 401 observer` (an observer enrolled in
  a course they can't read), `invitation temporary invitations` (a
  mismatched `?invitation=` from a user with temporary invitations). The k6
  tab update and roster custom-links sites now fire only in the cases they
  name (17 tabs on the k6 default config; an `admin-analytics` tool).
- cp24 proxied counts for the area: 0 in suite, 0 out of suite (unchanged).

## Commits (on rust-port)

- 78dd3913acc courses: serve tabs, settings, roster user in Rust

## What changed

- Tabs API (`courses/tabs.rs`): course, user, account and group tabs are
  built by the shared nav builders in `page/nav.rs`:
  - K-5 subject and homeroom courses, horizon courses, the canvas_k6_theme
    default configuration, LTI 2 apps, smart search, youtube migration,
    the accessibility checker, and nav menu links. Course links keep their
    unordered query; account and user links are ordered by account_id, id.
  - The API keeps People on templates and the limited-access tabs, and
    counts only plugin conferences (`api: true` in `available_section_tabs`).
  - Item banks override (`/item_banks` with AMS, else `/banks`), removal
    without management rights, and quiz LTI tab removal, in Rails' order.
  - Tab update stores `hidden: false` for a shown tool's tab.
  - Site-admin account tabs: release notes, no admin tools.
  - The few private nav helpers this needed are now `pub(crate)`.
- courses#settings:
  - No global announcements are rendered (Rails never sets them here).
  - Turnitin comments when the account chain has Turnitin.
  - Sortable tabs JSON: nav menu links in `make_tab`'s key order. A tab
    saved in `tab_configuration` keeps its saved keys and gets the copied
    keys in `tabs_available`'s order.
  - Item banks and the dynamic tabs (pacing, search, accessibility,
    youtube migration, notebook) map to their route helpers.
- Roster user (`roster_user.rs`):
  - Logins come from `users::show_page::logins_fieldset`, made
    `pub(crate)`. Its per-login rights are now `login_perms`. This covers
    SSO, other-root and MFA logins and the masquerade subset check.
  - `avatar_url` is a full `avatar_url_for_user` port (settings modes,
    attachment and external sources, gravatar, thumbnail URLs).
  - Recent messages: `context_pages/messages.rs` now takes a course or a
    group (`MsgContext`), and the course page renders the messages in both
    the classic and the profiles template.
  - Custom links only fall back for `admin-analytics` tools (`TOOL_IDS`).
- courses#show:
  - No global announcements.
  - The 401 page renders "Not Yet Available" for a claimed course or a
    pending enrollment that hasn't started (`not_started_message`, shared
    with discussions). It also renders the invalid-invitation message and
    the viewer's own `OBSERVED_USERS_LIST`. The shared 401 page gained an
    `unpublished` option.
- update_settings: turning course paces off removes the Course Pacing
  overrides inline in test mode (`writes::remove_pacing_overrides_inline`).
- Invitations: reject goes through `enrollments::api::reject_invited_enrollment`.
  A `?invitation=` naming another enrollment takes Rails' lookup path.
- self_unenrollment concludes through `enrollments::callbacks::transition`.
- `needs_grading_count`: index and show sum the three NeedsGradingCountQuery
  counts with section-limited visibilities.

## Gates

- Gate 1 (`rust/scripts/w25-courses-home/run.sh all`, slot 2): 96/96 identical.
  This includes logged-out and unauthorized cases, tab writes with row
  diffs, invitation reject, self unenrollment, and recent messages on course
  and group pages, and paces turned off with pacing overrides. Every case
  is served by Rust.
- Gate 2: 48 check-suite files that hit the touched routes (885 examples,
  external and rust), then people, people_settings, profile and tabs_api
  again on the final binary, then the five files that PUT course settings
  after the rebase. Every rust failure passed on a rerun, except
  `course_settings_spec.rb:812`, which also fails on Rails alone.
- Gate 4: dropping `icon` from the saved-tab merge made the settings cases
  DIFF (11 of 13).

## Left (64), and why

- home_html.rs (29):
  - Locale renderers: stream, to-do, coming up, recent feedback, classic
    modules or syllabus, new course form.
  - Observer, K-5 user, horizon and homeroom homes, and K-5 subject homes.
  - Invitation flows: locale, for_reload, a stored flash, an accepted
    invitation still invited, the banner row.
  - The public description page.
  - Markdown names and emails in invitation rows (`mt_value`; i18n area).
  - roster_user_services (UserService plugin enablement).
  - Wiki block editor and locked front page.
  - The non-HTML format suffix.
- misc.rs (9): effective due dates with grading periods or special
  assignments, CourseProgress with module overrides, restore_version YAML,
  completion requirements, and an a11y `Unsupported` passthrough.
- roster_user.rs (5): target facts guard, temporary enrollments (viewer
  and target), user services, admin-analytics custom links.
- invitation.rs (5), fuc_tail.rs (4), self_enroll.rs (2), settings.rs (1),
  show_index.rs (2), locks.rs, html.rs, w16_b2.rs, tabs.rs, settings_html.rs
  (1 each):
  - Session invitation states; the youtube scan service and
    MustViewModuleProgressor.
  - Redcarpet markdown and captcha; mastery path sync; unported course_json includes (serializers) and temporary
    invitations.
  - Quiz locked_for; built-in role rows; the grade_export endpoint; the k6
    full-hash update; K-5 configured tool tabs.
