# Wave 12 graphql-writes (slot 4)

## Cost
| Start (UTC) | End (UTC) | Ruby lines (`route-groups.md`) | Rust lines added (`rust/crates/*`) | Commits | Shared-layer | Blockers |
| --- | --- | --- | --- | --- | --- | --- |
| 2026-11-27 15:20 | 2026-11-28 06:27 | 30,855 (graphql group) | about +4,900 / -10 | round 1: `af8bc9ccc69` `f5374b184f9` `d99bf643c00` + 6 register lines; round 2: `b03310a2aa0` `40efc55d0ca` `14de7440818` `0fca539a2c6` `b05064ff034` `6916130e988` `66c3576b975` `bf1295b8c80` `4b707d65acb` `6782e147c4a` `78db50967d7` `8c6972909b9` | `af8bc9ccc69` (`outcomes_rubrics` common), `40efc55d0ca` (submissions `read_state`), `0fca539a2c6`/`b05064ff034` (`enqueue_submission_save_jobs`), `66c3576b975` (`Ctx`/`Csrf` Clone, `inbox::serialize`, two inbox serializers) | assignment create/update for discussion topics; Submission#save callbacks; build-slot queue (30-60 min per release build) |

## Ported (about 115 cp11 requests moved)
- Outcomes (37): Update/CreateLearningOutcome, CreateLearningOutcomeGroup, Move/DeleteOutcomeLinks, SetOutcomeFriendlyDescription (`f5374b184f9`). ImportOutcomes (3) with its Progress::Work job (`b03310a2aa0`).
- SetOverrideScore (12) with the override grade-change audit row; Create/DeleteUserInboxLabel (2) (`d99bf643c00`).
- `14de7440818`: PostAssignmentGrades (2, Progress job), CreateAllocationRule (2), InboxUpdateSubmissionsReadState (1), CreateDiscussionTopic "not found" (2), UpdateDiscussionEntry pinType "none" (1), UpdateDiscussionTopic plain course topics (1 of 41). Also fixed: the delayed-post job now records the self sender (CreateDiscussionTopic had the same drift), and topic stream items use `course_code`.
- `6916130e988`: a student's first graded CreateDiscussionEntry submits through `submit_homework` (part of the 8; checkpoints, overrides, groups and attachments still fall back).
- `bf1295b8c80`: CreateConversation (6 of 11) and AddConversationMessage (10 of 10) run the ported REST handlers with the mutation's arguments.
- `8c6972909b9`: CreateStudentSubmissionComment with a reviewer submission (13) completes the assessment request and submits the peer review sub assignment.

## Gates (each target on a build of current HEAD plus its change; `/health_check` 200)
1. HTTP + DB parity (`rust/scripts/graphql/w12/*.sh`, pseudonym sessions with real 200 bodies, each with a refused user): outcomes 29/29, import 4/4, override 6/6, labels 6/6, grades 6/6, readstate 6/6, pin 15/15, topic 7/7, entry 8/8, inbox 13/13, pr 6/6; DB verify 0 diffs for all. `w10/create_topic.sh` 13/13 + DB after the CreateDiscussionTopic changes.
2. Check suite, both modes: outcomes 35/35, grade_override 12, conversations 20+30+11, discussions edit/new/topic_show/reply_attachment/split_screen/pin_post, announcements_teacher, educator_announcement_creation, gradebook_anonymous_moderated, peer_review_widget, submission_comments, context_modules_progressions, calendar2_month, peer_reviews_student 54, student_comment 9: all pass in external and rust (no rust-only failures).
3. Served by Rust during gate 2: outcomes 33/33, SetOverrideScore 10/10, PostAssignmentGrades 2/2, CreateAllocationRule 2/2, AddConversationMessage 10/10, CreateConversation 6/10, CreateStudentSubmissionComment 15/15, CreateDiscussionTopic 27 (26 still proxied: assignment 19, group category 2, overrides 2, locked message 2, broadcast 1), UpdateDiscussionTopic 1 (39 proxied: assignment 31, notifyUsers 3, announcements 2, file 1, group 1, overrides 1).
4. Negative control: skipping the score write in SetOverrideScore and the outcome update failed grade_override_spec 4/12 and outcome_spec 5/18; reverted.

## Left
- UpdateDiscussionTopic (39) / CreateDiscussionTopic assignment (19): need UpdateAssignment/CreateAssignment with a discussion submittable and the Checkpoints services, not ported anywhere. The remaining non-assignment topic edits need attachments, group subtopics, ungraded overrides, announcement lock rules or notifications.
- UpdateSubmissionScore (3): `submission.update(score:)` runs Submission's full save callback chain, which only exists in Rust as `grade_student` / `submit_homework`.
- UpdateAccountNotificationPreferences (2): payload is slot 15's GetAccountNotificationPreferences serializer.
- DeleteConversations (1): `remove_messages` regenerates the conversation stream item; small now that slot 14 has the writer, not done.
- 1-request tail: AcceptEnrollmentInvitation for students (Enrollment after_save chain), entry participant report (notification), CreateInboxSubmissionComment (payload serializer), CreateDiscussionTopic broadcast/locked message.

## Incidents
- `b05064ff034` (a register line) landed while its companion visibility commit was refused, so HEAD did not compile until `0fca539a2c6`; the parent was told.
- Early in round 1 an unscoped `pkill -f 'cargo build -p canvas-server'` (only my own debug build matched).
