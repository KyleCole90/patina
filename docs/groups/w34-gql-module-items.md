# Module item and progression reads, wave 34

Implementation and regression cases landed in da000c16a98. The field
executor filters fragments by concrete content type before resolving
identity fields. URLs, tag-backed tools and subheaders read ContentTag.
Mastery paths use the conditional release rules for the viewer. Saved
progressions use the existing node access checks, module requirement
decoder and submission statistics helpers. An unchanged evaluation
still runs the user touch that Rails performs after saving.

## Results

| Gate | Before | After |
|---|---:|---:|
| moduleItem identical | 155/380 | 380/380 |
| moduleItem Rust-only 5xx | 215 | 0 |
| moduleItem incorrect fragment payloads | 10 | 0 |
| ModuleProgression, Requirement and ModuleStatistics | 33/135 | 135/135 |
| Five-role module coverage | 363/690 | 690/690 |
| Public tables differing | error_reports, users | none |
| w34/module_items.py populated cases | 0/11 | 11/11 |
| cp29 UI forms | 271/271 | 271/271 |
| w30–33 replay | 4199/4205 | 4201/4205 |
| Fallback sites in touched files | 0 | 0 |

The cp33 entry-point total of 225 includes the ten HTTP 200 differences.
The five roles each matched 138/138. Slot 6 used isolated servers on an
internal network and identical set C snapshots. For the field sweep,
first load Module.progression as the student and retain the resulting
progression in the seed. Its created_at comes from the database clock,
outside request time freezing. The module filter covers Module-prefixed
types, Requirement, ExternalUrl and SubHeader except the connection and
edge under User.courseProgression. Including those after integrating the
user worker gave 715/715 and no public table differences. Rails returned
the selected key in 306 responses. The populated cases exercise matching
and nonmatching fragments, mastery rules, saved requirements, permissions
and the unchanged save callback. No outside service was involved.

G4 let _id bypass the type test and reproduced ten payload differences
(680/690). Restoring the clean binary returned 690/690 with no DB diff.
Gate check and build passed. GraphQL library tests passed 55 with one
ignored. Write safety found zero fallbacks after a write.

## Regression details and limits

- UI replay matched 269 HTTP 200 and two 404 responses. All 35 w30–33
  files met or exceeded cp33. Notifications and discussion writes each
  gained one match. The four inbox differences are the known participant
  order in createConversation. The first 345/345 modules run lacked Rust
  markers on two GetFilesQuery responses. All 12 related cases had the
  marker on retry. After merging concurrent node changes, all 345/345
  were served by Rust, plus 11/11 populated cases, 25/25 content, 10/10
  inbox nodes, 63/63 people and 86/86 grading.
- A separate matching ModuleExternalTool.domain probe returned the same
  HTTP 500 on both sides. Rails declares the field but ContentTag lacks
  the method. Only the process-specific object address in the error
  report differed. This extra probe is outside the 11 deterministic cases.
- The generated probes include matching Rails errors and null parents.
  They do not establish arbitrary nested selections, legacy malformed
  requirement data or every blueprint configuration.
