# Grade Summary's UpdateRubricAssessmentReadState, plus the shared Inbox path.
import base64
CASES = []
compare_reports = True
sid = S['submission']
relay = base64.b64encode(f'Submission-{sid}'.encode()).decode()
rubric = '''mutation UpdateRubricAssessmentReadState($submissionIds: [ID!]!) {
  updateRubricAssessmentReadState(input: {submissionIds: $submissionIds}) {
    submissions { _id hasUnreadRubricAssessment }
    errors { ...Error }
  }
}
fragment Error on ValidationError { attribute message }'''
unread = """INSERT INTO content_participations
  (content_type,content_id,user_id,root_account_id,workflow_state,content_item,created_at,updated_at)
  VALUES ('Submission',%d,%d,%d,'unread','rubric','2026-01-01','2026-01-01')""" % (sid,S['student_id'],S['root'])
for role in ['teacher_pid','student_pid','outsider_pid','logged_out']:
    for label,ids in [('empty',[]),('legacy',[sid]),('relay',[relay]),('missing',[sid,99999999,99999999]),
                      ('invalid',['!']),('wrong',['VXNlci0x']),('duplicate',[relay,str(sid)])]:
        CASES.append((label+'-'+role,None,rubric,{'submissionIds':ids},S.get(role),'w'))
    CASES.append(('unread-'+role,None,rubric,{'submissionIds':[sid]},S.get(role),'w',unread))
    CASES.append(('typed-'+role,None,'''mutation Mark($input:UpdateRubricAssessmentReadStateInput!) {
      mark:updateRubricAssessmentReadState(input:$input) {
        __typename submissions { id _id seen:hasUnreadRubricAssessment __typename }
        errors { message attribute __typename }
      }
    }''',{'input':{'submissionIds':[sid,99999999]}},S.get(role),'w'))
    for read in [True,False]:
        CASES.append(('inbox-'+str(read)+'-'+role,'ops_w12_writes.rs','DOC_SUBMISSIONS_READ_STATE',
            {'submissionIds':[sid,99999999], 'read':read},S.get(role),'w'))
    CASES.append(('inbox-wrong-'+role,'ops_w12_writes.rs','DOC_SUBMISSIONS_READ_STATE',
        {'submissionIds':['VXNlci0x'], 'read':True},S.get(role),'w'))
