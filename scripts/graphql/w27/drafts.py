# The Student Assignment page's DeleteSubmissionDraft operation.
import base64

CASES = []
compare_reports = True
ui = '''mutation DeleteSubmissionDraft($submissionId: ID!) {
  deleteSubmissionDraft(input: {submissionId: $submissionId}) {
    submissionDraftIds
    errors { ...StudentAssignmentError }
  }
}
fragment StudentAssignmentError on ValidationError { attribute message }'''
typed = '''mutation Remove($input:DeleteSubmissionDraftInput!) {
  discard:deleteSubmissionDraft(input:$input) {
    __typename ids:submissionDraftIds errors { attribute message __typename }
  }
}'''
sid = S['submission']
relay = base64.b64encode(f'Submission-{sid}'.encode()).decode()
single = """INSERT INTO submission_drafts (submission_id,submission_attempt,body,active_submission_type)
VALUES (%d,2,'a draft','online_text_entry');""" % sid
multiple = single+"""
INSERT INTO submission_drafts (submission_id,submission_attempt,active_submission_type)
VALUES (%d,1,'online_upload');
INSERT INTO submission_draft_attachments(submission_draft_id,attachment_id)
SELECT id,%d FROM submission_drafts WHERE submission_id=%d AND submission_attempt=1;
""" % (sid,S['file'],sid)
for role in ['student_pid','teacher_pid','outsider_pid','logged_out']:
    for label,key,sql in [('single',sid,single),('multiple',relay,multiple),('empty',sid,''),
                          ('missing',987654321,''),('wrong','VXNlci0x',''),('invalid','!',''),
                          ('deleted',sid,single+"UPDATE submissions SET workflow_state='deleted' WHERE id=%d"%sid)]:
        CASES.append((label+'-'+role,None,ui,{'submissionId':key},S.get(role),'w',sql))
    CASES.append(('typed-'+role,None,typed,{'input':{'submissionId':str(sid)}},S.get(role),'w',multiple))
