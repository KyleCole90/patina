# w5 graphql-modules (slot 1)

Gemini ran this worker for about 2h20m, then a quota error cut it off with
the ops_modules.rs port uncommitted. Opus took over at 21:59 UTC, build-checked
the leftover, gated it in both modes and committed it. End 01:35 UTC.

## Commits
- `9c80bca8158` db queries for module items and peer reviews (Gemini)
- `01d8ec5ec1e` port module items and peer review ops (leftover, gated by Opus)
- No shared-code commits. Lines: +3,151 / -22 over both commits.

## Requests moved (Gate 3, rust mode, same spec files)
| Op | cp4 before | after |
|---|---|---|
| GetModuleItemsQuery (6 context_modules_v2 teacher files) | 527 proxied (ExternalTool 292, quiz 119, File 68, ...) | 769 rust, 0 proxied |
| GetCourseModulesForPeerReviews (top 5 student files) | 201 proxied (all files) | 137 rust, 11 proxied |

## Gates
1. HTTP parity: not run. No http_diff script was written in the time box;
   parity rests on gate 2. Open item.
2. Check suite: 11 files, external vs rust, all equal: assign_to 80/80
   (external 2 failures, rust 0), teacher 88, items_teacher 43,
   add_module_items 21, module_action 34, blueprint 4, context_modules_student
   93, k5_course_dashboard 24, k5_course_grades 21, progressions 21,
   module_selective_release_student 10. 0 failures in rust mode.
   Rerun on a build of HEAD `5804d2d7158` (5 of the files): all pass both modes.
3. Served by Rust: numbers above. Remaining fallbacks:
   `GetCourseModulesForPeerReviews student module overrides` (8),
   `... student DA item overrides` (3).
4. Negative control: get_module_items forced to null legacyNode;
   add_module_items 20/21 fail, blueprint 4/4 fail. Reverted (never committed).

## Still a fallback
- Peer-review op for students with module overrides or DA item overrides
  (visibility rules not modelled).
- GetModuleItemsQuery: non-admin viewers, section-limited admins, File items
  with thumbnails/media, sub_assignments, checkpoint and group discussions,
  non-UTC time zones. None hit by the gated specs.
