# Wave 6: modules-html (slot 1)

Gemini was cut off by quota; Opus took over 09:14-13:27 UTC. Its unwired
leftovers built; review fixed unescaped strings, a stray "View Assign To"
in module_html, and a student module_html case where Rails returns 500.

## Requests moved (Gate 3, rust server log, the 8 spec files below)
| target | cp5 proxied | now Rust / proxied (top reason) |
|---|---:|---:|
| context_modules#index | 959 | 375 / 94 (V2 student 52, LTI tools 17, user prefs 9) |
| items_html | 313 | 305 / 0 |
| bulk_items_html | 27 | 29 / 0 |
| module_html | 3 | 3 / 0 |

## Gates (build of HEAD 0054e2419e2 + wiring)
1. `rust/scripts/modules/html_diff.sh`: 97/97 identical. Cases: teacher, students,
   observer, outsider, anon; unpublished/locked modules and items, `<script>` names.
   Normalized: ERB whitespace, two comments, layout `&#x2f;` (page/).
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
External mode run only for failing ids (time).

## Remaining fallbacks
- `context_modules#index V2 student view`: added for :82/:413, which later
  failed with it too; probably removable, unverified.
- `modules peer review sub_assignment info`: Rust doesn't render teacher
  peer review info (Gemini code keyed on a tag PeerReviewSubAssignment lacks).
- `DA filter for quiz/discussion module item`: switch to modules-writes'
  `filter_tags_for_da` (23a3859665d) needs selective-release spec runs.
- progressions HTML (19): view ported (`progressions_html`), not wired,
  web_actions.rs was another worker's dirty file; no parity yet.

## Commits
a5532ea437a views + parity script; 04930741c69, 4306a6c379d, 95df5933094
registry lines; 2e884a3cc62 fallbacks; 652ace628b9 route wiring (shared
modules.rs, small separate commit). Dead stubs left in web_actions.rs.
