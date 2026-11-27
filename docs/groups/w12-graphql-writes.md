# Wave 12 graphql-writes (slot 4)

## Cost
| Start (UTC) | End (UTC) | Ruby lines (`route-groups.md`) | Rust lines added (`rust/crates/*`) | Commits | Shared-layer | Blockers |
| --- | --- | --- | --- | --- | --- | --- |
| 2026-11-27 15:20 | 2026-11-27 21:14 | 30,855 (graphql group) | +1,738 / -1 | `af8bc9ccc69`, `f5374b184f9`, `2a88472e0d4`, `63459d7a06f`, `593034573c0`, `d99bf643c00`, `5737177e9b0`, `cc50aa72161`, `4e7ba515a18` | `af8bc9ccc69`: `outcomes_rubrics.rs` `mod common` -> `pub(crate) mod common` | conversation stream items (slot 14 helper); assignment create/update for discussion topics; build-slot queue (~30-40 min per release build) |

## Ported (51 cp11 requests moved)
- `f5374b184f9` outcome management (37): `UpdateLearningOutcome` 12, `CreateLearningOutcome` 7, `CreateLearningOutcomeGroup` 4, `MoveOutcomeLinks` 4, `DeleteOutcomeLinks` 4, `SetOutcomeFriendlyDescription` 4. Success paths only; validation and execution errors, global (site admin) contexts, rubric propagation, rollup flag, blueprint outcomes fall back by name.
- `d99bf643c00` `SetOverrideScore` (12) with the override grade-change audit row (default scheme letter, `submission_version_number` 0 like Rails); `CreateUserInboxLabel` / `DeleteUserInboxLabel` (2). Custom grading schemes fall back.
- `MoveOutcomeLinks` returns `ContentTag.where(id:)` like Rails (same unordered query on the same state).

## Gates (binary at HEAD `00ad8a2f104` + mine; `/health_check` 200; `table_tests` 1/1)
1. HTTP + DB parity: `scripts/graphql/w12/outcomes.sh` 29/29 + DB 0 diffs; `override.sh` 6/6 + DB 0 diffs (scores, audit rows); `labels.sh` 6/6 + DB 0 diffs. Each includes a refused user (student / outsider).
2. Check suite (both-modes, suite ids): outcome_spec 18/18, sub_account_outcomes_spec 14/14, account_admin_state_outcomes_spec 3/3, grade_override_spec 12/12, conversations_spec 20/20 in both external and rust.
3. Served by Rust during gate 2: outcome mutations 33/33 (UL 12, CL 7, CG 3, MV 3, DL 4, FD 4); SetOverrideScore 10/10; labels 2/2; 0 fallbacks.
4. Negative control: rebuilt with the score write in `SetOverrideScore` and the outcome update skipped: grade_override_spec failed 4/12 (`[1:1:2:1,1:1:2:2,1:2:2:1,1:2:2:2]`, saved override not shown) and outcome_spec 5/18 (edit outcome, calculation method/int, ratings), then reverted. A first control that only changed the response `title` failed nothing (the UI shows its own input), so it did not count.

## Left (blockers and tail)
- `CreateConversation` (11) / `AddConversationMessage` (10): WIP in `/scratch/wave12-leftovers/graphql-writes/inbox-wip/` (Gate 1 6/13, payload fixes listed). Blocked: Rails writes conversation StreamItems; the ported inbox helper (`add_message_to_conversation`, slot 14) does not, so the REST create/add_message port has the same drift.
- `UpdateDiscussionTopic` (41) and `CreateDiscussionTopic assignment` (21): 28 of 40 captured updates carry `assignment` (UpdateAssignment/CreateAssignment with a discussion submittable plus Checkpoints services), not ported anywhere. The other 12 (announcements with `notifyUsers`, file, group category, ungraded overrides) stay proxied.
- `CreateStudentSubmissionComment peer review` (13), `CreateDiscussionEntry graded topic` (8): need `submit_homework` (slot 5).
- `UpdateAccountNotificationPreferences` (2): payload is the `GetAccountNotificationPreferences` serializer (slot 15).
- Tail not started: `ImportOutcomes` (3, Progress::Work job payload), `UpdateSubmissionScore` (3), `PostAssignmentGrades` (2), `CreateAllocationRule` (2), `DeleteConversations`, `AcceptEnrollmentInvitation`, `InboxUpdateSubmissionsReadState`, `CreateInboxSubmissionComment`, entry participant report, invalid pinType (1 each), CreateDiscussionTopic error fallbacks (groupCategoryId 3, not found 2, overrides 2, locked msg 2, broadcast 1).
