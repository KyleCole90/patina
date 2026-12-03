# w16 page-tools

Worker page-tools, slot 3. The page shell sent a page to Rails whenever a tool
with a nav or other placement was in its chain ("LTI tools"), so with real
accounts nearly every HTML page went to Rails. The shell now renders tools the
way Rails does.

## Ported (b6b1b6e92ba, shared piece)

- Course, account, group and user nav tool tabs: `label_for` per locale,
  `visibility`, `default: disabled`, `windowTarget`, `required_permissions`
  (comma split, every right on the context), `root_account_only` on
  sub-accounts, LTI 1.3 tools under `lti_registrations_next` deployments
  (context control paths; a group uses its context), Quizzes 2 tabs behind the
  item-banks flags, the "Item Banks" relabel.
- LTI 2 message handler tabs (`lti/message_handler_N`, closest binding), in the
  section tabs, settings tab JSON and tab_configuration.
- Global navigation tools from Rails' own SQL (no ORDER BY), labels, icons,
  window target.
- User nav tools (root tools, "admins" needs the admin role).
- Editor buttons with 1.3 tools and for groups; CSP filters 1.3 tools by
  deployments; `top_navigation_tools` is [] for a nil context.
- `sis_grade_export_enabled` (post_grades flag or any post_grades tool,
  1.1/1.3/LTI 2) shared for POST_TO_SIS.

Fallback sites removed: "LTI tools" (2), "LTI tool nav tab" (2), "tool
placement settings" (2), "tool labels or permissions", "tools on a sub-account
page", "item banks tool", "LTI 1.3 editor_button tool", "CSP with LTI 1.3
tools", "global_navigation LTI 1.3 tool", "global_navigation tools without
ORDER BY", "global_navigation tool labels, permissions or environments", and
the any_tool_placements gate.

## Area commits

- c1dd223c428 calendar: removes "calendars#show LTI tools"; the event form's
  conference check is Rails' conference_selection tool or plugin test.
- dfba7397c40 POST_TO_SIS in course home, modules and account settings from
  sis_grade_export_enabled (they used the wrong rule; the tool gate hid it).
- 8e3935d5181 accounts: 401 pages fall back when the root lists
  top_navigation tools.
- 0ad7749c109 scripts: gate 1 (`rust/scripts/page-tools/`).

## Left, and why

Narrow fallbacks that remain (each needs a case the fixtures don't have, or
state from another area):
- "LTI 2 apps or plugin settings": now only plugin settings outside the list
  and conference_selection tools in the chain (conference tabs not ported).
- "global_navigation tool required_permissions" (needs the page context's
  rights), "global_navigation tool environments" (1.1), "global_navigation
  icon", "global_navigation current page".
- "top_navigation tools without a course or account": user-context pages
  (calendar, user files) list the user's account's tools.
- "unauthorized account page with top_navigation tools": the account 401
  pages render without the account context (also wrong without tools:
  CONTEXT_TIMEZONE, HORIZON_ACCOUNT, FEATURES).
- Odd YAML types ("tool label not a string", "tool labels not a hash", "tool
  setting not a string", "tool text not a string", "tool root_account_only"),
  "group editor_button tool" (tools in the group itself), "LTI 2 post_grades
  handler under tii migration", "CSP with LTI 1.3 tools under another root".
- Page-specific, in other areas' files: "courses#settings sub_navigation LTI
  tools", "courses#show modules menu_tools", "assignments#show
  assignment_menu external tools"; the tabs API (routes/courses/tabs.rs).

Pre-existing differences gate 1 found with and without tools (not tools):
gradebook GRADEBOOK_OPTIONS key order, student grades course order, /profile
writes (folders root_account_id 0, position), asset_user_accesses
membership_type and view_score, group welcome apostrophes, dashboard
STUDENT_PLANNER_GROUPS, account 401 ENV, course settings hidden input order.

## Gates

- Gate 1 (`rust/scripts/page-tools/`, 124 cases: admin, sub-admin, teacher,
  student, logged out; course, sub-course, account, sub-account and user
  pages; two identical fixtures, HTTP + ENV + HTML + row diff), v5:
  with tools 90/124 identical, 75 served by Rust (base: 2); without tools
  76/124, 100 served. No case differs only with tools beyond harness noise
  (conversation_cache_key holds the uuid) and the pre-existing grades order.
- Gate 2, external and rust, check-suite ids, 21 files (navigation x4, sis and
  admin settings tabs, post grades x2, assignment external tool and quiz LTI,
  module external tools, blueprint tools, RCE toolbar, courses original,
  course settings, profile, account settings, groups navigation, section tabs,
  calendar general, dashboard): 411 examples, 0 failures in external; rust 1
  failure (course_settings_spec:579, a selenium URI error), passed 2/2 rerun.
- Gate 4 in /scratch/cargo/w16-page-tools-neg: root_account_only ignored;
  gate 1 shows the hidden tab on 10 of 18 sub-account cases.
