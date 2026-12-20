"""Set C. Exercise nonempty assignment children and private user connections."""
CASES = []
override = f"""
INSERT INTO assignment_overrides
(assignment_id, root_account_id, set_type, set_id, title, workflow_state,
 created_at, updated_at, due_at_overridden, due_at)
VALUES ({S['assignment']}, {S['root']}, 'CourseSection', {S['section']}, 'Section', 'active',
 '2026-12-10', '2026-12-10', true, '2026-12-18');
"""
invite = f"""
UPDATE enrollments SET workflow_state='invited' WHERE id={S['enrollment']};
UPDATE enrollment_states SET state='invited', restricted_access=false
 WHERE enrollment_id={S['enrollment']};
"""
participant = f"""
INSERT INTO discussion_topic_participants
(discussion_topic_id, user_id, root_account_id, workflow_state, created_at, updated_at)
VALUES ({S['topic']}, {S['student_id']}, {S['root']}, 'read', '2026-12-10', '2026-12-10')
ON CONFLICT DO NOTHING;
"""
for role in ("teacher", "student", "observer", "admin"):
    pid = S[role + "_pid"]
    CASES.append((role+"-override", """{ assignment(id:%s) {
      assignmentOverrides(first:1) { edges { cursor node { _id id title assignmentId
        dueAt allDay allDayDate unassignItem createdAt updatedAt set { __typename } } }
        pageInfo { hasNextPage endCursor } }
      assignedToDates { id title base dueAt set { id type } }
    } }""" % S["assignment"], {}, pid, "w", override))
    CASES.append((role+"-invite", """{ enrollmentInvitations {
      _id id state type userId course { _id name }
    } }""", {}, pid, "w", invite))
    CASES.append((role+"-comments", """{ user(id:%s) {
      commentBankItemsConnection(first:1) { nodes {
        id _id comment userId courseId assignmentId createdAt updatedAt
      } pageInfo { hasNextPage totalCount } }
    } }""" % S["teacher_id"], {}, pid))
    CASES.append((role+"-participant", """{ user(id:%s) {
      discussionParticipantsConnection { nodes { id workflowState read posted }
        pageInfo { totalCount } }
    } }""" % S["student_id"], {}, pid, "w", participant))
    CASES.append((role+"-submissions", """{ user(id:%s) {
      courseWorkSubmissionsConnection(first:2) { nodes { id _id assignmentId userId state }
        pageInfo { hasNextPage totalCount } }
      viewableSubmissionsConnection { nodes { id _id assignmentId userId state } }
    } }""" % S["student_id"], {}, pid))

extra = f"""
UPDATE assignments SET has_sub_assignments=true WHERE id={S['graded_assignment']};
INSERT INTO assignments
(context_id,context_type,root_account_id,title,type,parent_assignment_id,sub_assignment_tag,
 points_possible,workflow_state,due_at,created_at,updated_at)
VALUES ({S['course']},'Course',{S['root']},'Reply','SubAssignment',{S['graded_assignment']},
 'reply_to_entry',4,'published','2026-12-24','2026-12-10','2026-12-10'),
 ({S['course']},'Course',{S['root']},'Topic','SubAssignment',{S['graded_assignment']},
 'reply_to_topic',6,'published','2026-12-23','2026-12-10','2026-12-10');
UPDATE assignments SET moderated_grading=true,final_grader_id={S['teacher_id']},
 grader_names_visible_to_final_grader=true WHERE id={S['assignment']};
INSERT INTO moderation_graders (assignment_id,user_id,anonymous_id,slot_taken,created_at,updated_at)
VALUES ({S['assignment']},{S['teacher_id']},'abcd1',true,'2026-12-10','2026-12-10');
INSERT INTO scheduled_posts (post_comments_at,post_grades_at,root_account_id,post_policy_id,
 assignment_id,created_at,updated_at)
SELECT '2026-12-15','2026-12-16',{S['root']},id,assignment_id,'2026-12-10','2026-12-10'
FROM post_policies WHERE assignment_id={S['assignment']};
WITH tool AS (
 INSERT INTO context_external_tools (context_id,context_type,root_account_id,name,shared_secret,
 consumer_key,workflow_state,created_at,updated_at)
 VALUES ({S['course']},'Course',{S['root']},'Local tool','test','local','active','2026-12-10','2026-12-10')
 RETURNING id
)
INSERT INTO lti_asset_processors (title,text,assignment_id,context_external_tool_id,workflow_state,
 created_at,updated_at,root_account_id)
SELECT 'Processor','Body',{S['assignment']},id,'active','2026-12-10','2026-12-10',{S['root']} FROM tool;
"""
for role in ("teacher", "student", "admin", "observer"):
    CASES.append((role+"-details", """{
      topic: assignment(id:%s) {
        checkpoints { name tag dueAt pointsPossible onlyVisibleToOverrides
          assignedToDates { title dueAt } assignmentOverrides(first:1) { nodes { _id } } }
      }
      work: assignment(id:%s) {
        scheduledPost { postCommentsAt postGradesAt }
        moderatedGrading { finalGrader { _id } finalGraderAnonymousId }
        graderIdentitiesConnection { nodes { anonymousId position name } }
        ltiAssetProcessorsConnection { edges { cursor node { _id title text externalTool { _id name } } } }
      }
    }""" % (S["graded_assignment"], S["assignment"]), {}, S[role+"_pid"], "w", extra))
