# Wave 24: courses (routes/courses*)

## Counts

- `Fallback(` in `routes/courses.rs` + `routes/courses/`: 183 at dbbdce41e99,
  159 after (net -24: 26 sites removed, 2 narrower sites added in batch 1;
  batch 2 replaced 3 broad sites with 3 narrow ones, net 0).
- cp23 proxied counts for the area: 0 in suite, 0 out of suite (unchanged).

## Commits (on rust-port)

- 766514f1455 web: share module views and file URLs with courses
- 5612c551c04 courses: serve 26 more update, tab and page sites
- 70538d203e4 courses: republish paces and keep wiki roles in Rust

## What changed

Batch 1:
- notebook: non-HTML formats render Rails' missing-template page.
- tabs update: odd `tab_configuration` values (nil items, symbol keys,
  indifferent hashes, tool ids) raise or save as Rails does; new entries keep
  `hidden: nil`; `touch_root_folder_if_necessary` creates and touches the
  root folder (Ruby `false != nil` makes this nearly every write).
- locks: same SQL as Rails for topic and assignment order (ties); the
  `touch_on_unlock` job for unlocks within the hour.
- statistics: quiz, question, submission and media rows;
  `number_to_human_size_mb` (base 1000, `truncate(2)`); quota from the
  account chain.
- modules home: file details and selective-release item lists via the
  modules area's helpers.
- course update: SIS stickiness (`override_sis_stickiness`), `for_reload`,
  custom visibility options, course/banner image (`update_image`'s `return`
  sits outside `format.json`, so a bad id or url+id silently skips the
  setting), `continue_to` (open redirects, illegal header characters raise
  after the save with the flash on the 500 page), homeroom and paces
  transitions, recalc misses. Settings audits follow `changed_settings`;
  an empty settings hash saves as NULL; `stuck_sis_fields` is rewritten only
  when the set changes; `touch_content_if_public_visibility_changed`
  creates the wiki.
- update_settings: `enable_course_paces`, `horizon_course` (with the
  horizon activation job); reports carry no `@context`.
- settings JSON: image and banner image attachments.

Batch 2:
- course update: `course_paces.find_each(&:create_publish_progress)` on date
  or term changes; `update_default_pages` creates the wiki; homeroom sync
  only falls back when `can_sync_with_homeroom?` holds; column audits follow
  the request's param order (`attributes=`).

## Gates

- Gate 1: `rust/scripts/w24-courses/run.sh all` 132/132 (reads incl. locks
  ties 3x each side, writes, unauthorized and logged-out cases). diff.py
  normalizes tag-edge whitespace and class attributes as student-view's
  gate does; the modules renderer differs only there.
- Gate 2 (both modes, check-suite ids): tabs_api 30, courses_api 427,
  course_statistics 2, course_settings 54, courses_original 26,
  context_modules 49; 0 regressions. Batch 2 re-ran courses_api and
  course_settings.
- Gate 4: a base-1024 mutant of `format_size_mb` fails gate 1 (batch 1).
  Batch 2 had no separate gate 4 (two more queued builds); its cases are in
  the same gate 1 harness.
- write-safety/check.py: no flags in touched files.

## What's left (159) and owners

- course update narrow sites: pacing override removal inline in test mode
  (grading/course pacing service), default wiki page roles re-save
  (pages), homeroom sync, republish then validation failure,
  disable_conditional_release inline (assignments), syllabus versions YAML,
  account/root account moves, disable_csp, content-only editors, events
  mixed with fields.
- courses#show (home_html 31): todo/coming-up and stream items in a locale
  (dashboard renderers are English-only), observers, k5/horizon homes
  (k5 owners), invitations.
- extra_actions (26): copy_course date shifting, enroll_users side effects,
  test student lifecycle, unenroll callbacks.
- tabs (15): LTI 2, nav_menu_links, horizon/k5 tabs; `page/context.rs`
  has the logic privately (shell area).
- roster_user (14): user services, avatars, logins, temporary enrollments.
- misc/invitation/settings_html/show_index/self_enroll/w16: effective due
  dates with grading periods, module overrides in progress, invitation
  flows, global announcements, turnitin, markdown course names (Redcarpet).
- courses.rs: `flag_error` Unported mapping and `impl From<Unported>`
  (flags/serializers adapters).
- statistics/modules home whitespace: the modules HTML renderer drops
  tag-edge whitespace (modules area).
