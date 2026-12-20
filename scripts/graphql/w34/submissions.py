"""Populated submission reads on the set C snapshot. Compare all public rows."""
exec(open(__file__.replace("w34/submissions.py", "w31/b_common.py")).read())
CASES = []
sid, aid = S["submission"], S["assignment"]


def probe(label, fields, setup, viewers=(T, ST)):
    for pid in viewers:
        CASES.append((f"{label}-{pid}", f'{{ submission(id:"{sid}") {{ {fields} }} }}', {}, pid, "w", setup))


probe("draft", """submissionDraft { _id activeSubmissionType body url submissionAttempt
    meetsAssignmentCriteria meetsTextEntryCriteria meetsUploadCriteria attachments { _id } }
    submissionHistoriesConnection { edges { cursor node { rootId attempt grade body
      submissionDraft { _id body } commentsConnection { nodes { comment } }
      rubricAssessmentsConnection { nodes { score } } } } }""", f"""
    INSERT INTO submission_drafts (submission_id, submission_attempt, active_submission_type, body)
    VALUES ({sid}, 2, 'online_text_entry', 'Draft body');
""")
probe("anonymous", """previewUrl commentsConnection { nodes { authorVisibleName author { _id } } }""", f"""
    UPDATE assignments SET anonymous_grading=true WHERE id={aid};
    UPDATE submissions SET posted_at=NULL WHERE assignment_id={aid};
    UPDATE submission_comments SET author_id={S['student_id']} WHERE submission_id={sid};""")
probe("moderation", """commentsConnection { nodes { authorVisibleName author { _id } } }""", f"""
    UPDATE assignments SET moderated_grading=true, final_grader_id={S['teacher_id']},
      grader_names_visible_to_final_grader=false WHERE id={aid};
    INSERT INTO moderation_graders (assignment_id,user_id,anonymous_id,slot_taken,created_at,updated_at)
    VALUES ({aid},{S['ta_id']},'alpha',true,'2026-12-01','2026-12-01');
    UPDATE submission_comments SET author_id={S['ta_id']} WHERE submission_id={sid};""")
probe("lti", "externalToolUrl previewUrl", f"""
    UPDATE submissions SET submission_type='basic_lti_launch', url='http://127.0.0.1/tool?id=123',
      resource_link_lookup_uuid='14ca8760-0db4-467d-91a9-1eb765f87a6c', cached_quiz_lti=true WHERE id={sid};""")
probe("lhotse", """autoGradeEligibility { issues { message } } autoGradeSubmissionErrors
    autoGradeSubmissionIssues { level message } aiGradeResult { _id attempt gradeData {
      id description comments rating { id description rating reasoning } } }""", f"""
    INSERT INTO feature_flags (context_type,context_id,feature,state,created_at,updated_at)
    VALUES ('Account',{S['root']},'project_lhotse','on','2026-12-01','2026-12-01');
    INSERT INTO auto_grade_results (submission_id, root_account_id, attempt, grade_data, created_at, updated_at)
    VALUES ({sid},{S['root']},1,'[{{"id":"1","description":"A","comments":"Good",
       "rating":{{"id":"2","description":"B","rating":2,"reasoning":"OK"}}}}]','2026-12-01','2026-12-01');""")
probe("vericite", """vericiteData { assetString score status state reportUrl target { __typename } }""", f"""
    UPDATE assignments SET vericite_enabled=true WHERE id={aid};
    UPDATE submissions SET turnitin_data='---
:provider: :vericite
:submission_{sid}:
  :similarity_score: 12
  :report_url: http://127.0.0.1/report
  :status: complete
  :state: complete
' WHERE id={sid};""")
probe("audit", """auditEventsConnection { edges { cursor node { _id eventType payload
    user { _id name role } createdAt } } }""", f"""
    INSERT INTO anonymous_or_moderation_events (assignment_id, submission_id, user_id, event_type, payload, created_at, updated_at)
    VALUES ({aid},NULL,{S['student_id']},'assignment_created','{{}}','2026-12-01','2026-12-01');""", (AD,T,ST))
probe("checkpoints", """hasSubAssignmentSubmissions subAssignmentSubmissions { assignmentId
    subAssignmentTag grade score gradeMatchesCurrentSubmission excused submittedAt enteredScore
    enteredGrade cachedDueDate late missing statusTag secondsLate }""", f"""
    UPDATE assignments SET has_sub_assignments=true, submission_types='discussion_topic' WHERE id={aid};
    INSERT INTO assignments (id, context_type, context_id, root_account_id, parent_assignment_id, type,
      sub_assignment_tag, workflow_state, grading_type, submission_types, title, created_at, updated_at)
    VALUES (901,'Course',{S['course']},{S['root']},{aid},'SubAssignment','reply_to_topic','published',
      'points','discussion_topic','Child','2026-12-01','2026-12-01');
    INSERT INTO submissions (assignment_id,user_id,course_id,root_account_id,workflow_state,submission_type,
      submitted_at,attempt,score,grade,posted_at,created_at,updated_at)
    VALUES (901,{S['student_id']},{S['course']},{S['root']},'graded','discussion_topic',
      '2026-12-01',1,4,'4','2026-12-01','2026-12-01','2026-12-01');""")
probe("quiz-history", """submissionQuizHistoriesConnection { nodes { _id attempt score
    workflowState versionNumber createdAt updatedAt extraAttempts } }""", f"""
    INSERT INTO quizzes (id,context_type,context_id,root_account_id,title,quiz_type,workflow_state,created_at,updated_at)
    VALUES (900,'Course',{S['course']},{S['root']},'Quiz','assignment','available','2026-12-01','2026-12-01');
    INSERT INTO quiz_submissions (id,quiz_id,user_id,submission_id,workflow_state,score,attempt,created_at,updated_at)
    VALUES (901,900,{S['student_id']},{sid},'complete',7,2,'2026-12-01','2026-12-01');
    UPDATE submissions SET quiz_submission_id=901 WHERE id={sid};
    INSERT INTO versions (versionable_id,versionable_type,number,yaml,created_at)
    SELECT 901,'Quizzes::QuizSubmission',i,'---
id: 901
workflow_state: complete
score: 5.0
created_at: 2026-12-01 00:00:00.000000000 Z
updated_at: 2026-12-01 00:00:00.000000000 Z
attempt: ' || i,'2026-12-01' FROM generate_series(1,2) i;""")
probe("assets", """ltiAssetReportsConnection { nodes { _id reportType title result
    launchUrlPath processingProgress asset { _id submissionId submissionAttempt } } }""", f"""
    INSERT INTO context_external_tools (id,shared_secret,consumer_key,name,workflow_state,created_at,updated_at,root_account_id)
    VALUES (901,'test','local','Local','active','2026-12-01','2026-12-01',{S['root']});
    INSERT INTO lti_asset_processors (id,assignment_id,context_external_tool_id,workflow_state,created_at,updated_at,root_account_id)
    VALUES (901,{aid},901,'active','2026-12-01','2026-12-01',{S['root']});
    INSERT INTO lti_assets (id,uuid,submission_id,submission_attempt,created_at,updated_at,root_account_id)
    VALUES (901,'14ca8760-0db4-467d-91a9-1eb765f87a6c',{sid},1,'2026-12-01','2026-12-01',{S['root']});
    INSERT INTO lti_asset_reports (report_type,timestamp,processing_progress,priority,lti_asset_id,lti_asset_processor_id,
      workflow_state,created_at,updated_at,root_account_id,visible_to_owner,title,result)
    VALUES ('similarity','2026-12-01','Processed',1,901,901,'active','2026-12-01','2026-12-01',{S['root']},true,'Result','OK');""")
probe("history-filter", """
    past: submissionHistoriesConnection(filter: {includeCurrentSubmission: false}) { nodes { rootId attempt } }
    graded: submissionHistoriesConnection(filter: {states: [graded]}, orderBy: {field: attempt, direction: descending}) {
      nodes { attempt body score } }
    pending: submissionHistoriesConnection(filter: {states: [pending_review]}) { nodes { attempt } }
    """, f"""
    INSERT INTO versions (versionable_type, versionable_id, number, created_at, yaml)
    SELECT 'Submission', {sid}, 0, '2026-11-01', replace(replace(replace(yaml,
        'attempt: 1','attempt: 0'),'body: hi','body: earlier'),'2026-12-', '2026-11-')
    FROM versions WHERE versionable_type='Submission' AND versionable_id={sid}
    ORDER BY number DESC LIMIT 1;""")

for role, pid in ROLES[:-1]:
    CASES.append((f"quiz-dates-{role}", f"""{{ course(id:"{S['course']}") {{ quizzesConnection {{ nodes {{
        _id assignedToDates {{ id base dueAt unlockAt lockAt }}
    }} }} }} }}""", {}, pid, "w", f"""
        INSERT INTO quizzes (id,context_type,context_id,root_account_id,title,quiz_type,workflow_state,created_at,updated_at,due_at)
        VALUES (900,'Course',{S['course']},{S['root']},'Quiz','assignment','available','2026-12-01','2026-12-01','2026-12-07');
        INSERT INTO assignment_overrides (quiz_id,set_type,set_id,created_at,updated_at,title,workflow_state,due_at,due_at_overridden)
        VALUES (900,'CourseSection',{S['section']},'2026-12-01','2026-12-01','Section','active','2026-12-08',true);
    """))
