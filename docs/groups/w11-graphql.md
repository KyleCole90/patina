# Wave 11 graphql (slot 4)

## Cost
| Start (UTC) | End (UTC) | Ruby lines (`route-groups.md`) | Rust lines added (`rust/crates/*`) | Commits | Shared-layer | Blockers |
| --- | --- | --- | --- | --- | --- | --- |
| 2026-11-27 08:53 | 2026-11-27 11:18 | 30,855 (18,446 SLOC) | +2,659 / -105 (5 commits) | `592bbe50cba`, `1d7f7f360e2`, `d1f6cd71fac`, `2c3dd7dbc24`, `0599d36c76e` | none | `commit.lock` queue (~35m); `submit_homework` (slot 5); `SetOverrideScore` audit write |

## Ported / Fallbacks (~70–79 cp10 reqs moved)
- `592bbe50cba` (`CreateDiscussionEntry` fallbacks, ~18–24 reqs): HTML `clean_canvas`, mentions + read refresh, `require_initial_post`, attachment stream items, teacher/repeat graded entries. Fallback: student first-submission graded topic.
- `1d7f7f360e2` (`GetCourseModulesForPeerReviews` overrides, 14 reqs): student/observer module + DA item overrides via `modules_rows`. 0 fallbacks.
- `d1f6cd71fac` (`GetEducatorCourses` 12 + `Update`/`Delete`/`RestoreDeletedDiscussionEntry` 9+2+4 = 27 reqs) + `discussionEntryVersions` DESC fix. Fallbacks: outsider not-found, invalid `pinType`.
- `2c3dd7dbc24` (`GetStudentSubmissionComments` attachments/media/sanitize + `TotalCountPageInfo`, 9 reqs): 0 fallbacks.
- `0599d36c76e` (`UpdateDiscussionEntriesReadState` multi-id, 2–5 reqs): 0 fallbacks.
- Unfinished WIP archived in `/scratch/wave11-leftovers/graphql/verified_patches/`: `CreateStudentSubmissionComment` peer review (13 reqs; Gate 1 6/6+DB, Gate 2 4/4, Gate 3 fell back on `PeerReviewSubAssignment#submit_homework`); `StudentContextCard` (10 reqs; Gate 1 3/3, Gate 2 failed 4/5 — tray did not render).

## Gates
1. HTTP+DB parity: `create_entry.sh` 8/8+DB; `pr_modules.sh` 5/5; `educator_courses.sh` 4/4; `entry_muts.sh` 13/13+DB; `student_comments.sh` 3/3; `entries_read_state.sh` 3/3+DB.
2. Check suite (`both-modes.sh --only "external rust"`): 70/70 pass in both modes across all 5 commits (25 + 14 + 19 + 9 + 3; zero rust-only failures).
3. Served by Rust: `CreateDiscussionEntry` 23 rust / 6 first-sub graded proxy; `GetCourseModulesForPeerReviews` 10/10 rust; `GetEducatorCourses` 1/1, `RestoreDeletedDiscussionEntry` 3/3, `Update`/`Delete` rust (1 invalid pinType proxy); `GetStudentSubmissionComments` 10/10 rust; `UpdateDiscussionEntriesReadState` 3/3 rust.
4. Negative control: broke `GetStudentSubmissionComments` (`nodes.clear()`); `student_comments.sh` failed 1/3 (2 diffs, exit 1) and `student_comment_spec.rb[1:1:3,1:1:4]` failed 2/2 (`"Nice Work!"`, `"doc.doc"`), then reverted.

## Remaining targets
- Finish WIP in `/scratch/wave11-leftovers/graphql/verified_patches/`: fix `StudentContextCard` (10) Gate 2 UI diff, and pair `CreateStudentSubmissionComment` (13) with `submit_homework`.
- Prepped Gate 1 scripts in `/scratch/wave11-leftovers/graphql/scripts/` (external baselines passed): `GetAssignments` (32), `GetStudentAssignment` + `WithReviewerSubmission` (18+13), `GetAccountNotificationPreferences` (10), `subscribeToDiscussionTopic` (2).
- Other cp10 targets: `UpdateDiscussionTopic` (41), `CreateConversation`/`AddConversationMessage` (20), `SetOverrideScore` (12, audit blocked), `UpdateLearningOutcome` (12), `GetEducatorContentQuality` (11).
