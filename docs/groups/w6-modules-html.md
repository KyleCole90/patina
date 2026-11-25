# Wave 6: modules-html (slot 1)

Gemini's run was cut off by a quota error; Opus (medium) took over at
09:14 UTC from its uncommitted, unwired leftovers (html_views.rs,
html_fragments.rs, db modules_html_rows.rs). They built; review fixed
unescaped static strings, a "View Assign To" button module_html must
not show, and a student module_html case where Rails returns 500.
End 13:15 UTC.

## Requests moved (Gate 3, rust server log, the 8 spec files below)
| target | cp5 proxied | now Rust / proxied (top reason) |
|---|---:|---:|
| context_modules#index | 959 | 375 / 94 (V2 student 52, LTI tools 17, user prefs 9) |
| items_html | 313 | 305 / 0 |
| bulk_items_html | 27 | 29 / 0 |
| module_html | 3 | 3 / 0 |

## Gates (build of HEAD 0054e2419e2 + wiring)
1. `rust/scripts/modules/html_diff.sh`: 97/97 identical. Cases: teacher, students,
   observer, outsider, anon; unpublished/locked/prereq modules, unpublished items,
   names with `<script>`/quotes. Allowed difference: ERB whitespace, two "dead code"
   comments, and the layout's `&#x2f;` (page/, minijinja) are normalized.
2. Rust mode, check-suite ids: perf teacher 132/132, perf student 93/93,
   context_modules 49/49, menu_tools 23/23, perf context_modules 6/6,
   context_modules_teacher 66/66 (after the peer-review fallback),
   modules2_teacher 86/88, modules2_student 40-41/43. The failures
   ([1:13:3], [1:14:3], :82, :413, :386 flaky) pass externally but also fail
   in rust mode with my routes proxied (cp5 run; V2 student index proxied in
   this run), so they are not from these views.
3. See table.
4. Renamed item ids in items_html: parity 42/97 differ, perf
   context_modules_spec 1 failure (vs 0); reverted.
Check-suite runs: rust mode for every file, external only for failing ids
(time); not run: selective_release specs (no route change for them).

## Remaining fallbacks
- `context_modules#index V2 student view`: added for :82/:413, which later
  failed with it too; probably removable, unverified.
- `modules peer review sub_assignment info`: Rust doesn't render teacher
  peer review info (Gemini code keyed on a tag PeerReviewSubAssignment lacks).
- `DA filter for quiz/discussion module item`: switch to modules-writes'
  `filter_tags_for_da` (23a3859665d) needs selective-release spec runs.
- progressions HTML (19): view ported (`progressions_html`), not wired,
  web_actions.rs was another worker's dirty file; no parity yet.
- module_html student with prerequisites (Rails 500), modules_perf off (404).

## Commits
a5532ea437a views + parity script; 04930741c69, 4306a6c379d, 95df5933094
registry lines; 2e884a3cc62 fallbacks; 652ace628b9 route wiring (shared
modules.rs, small separate commit). Dead stubs left in web_actions.rs.
