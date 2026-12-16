# Grade Summary's complete Submission fragment, also used by GetAssignments.
from pathlib import Path
import base64

CASES = []
compare_reports = True
source = Path('rust/crates/web-graphql/src/routes/graphql/ops_reads/get_assignments.graphql').read_text()
fragments = source[source.index('fragment RubricAssociation on'):source.index('fragment LtiAssetProcessorFragment on')]
ui = '''mutation UpdateSubmissionStudentEnteredScore($submissionId: ID!, $enteredScore: Float!, $courseID: ID!) {
  updateSubmissionStudentEnteredScore(input: {submissionId: $submissionId, enteredScore: $enteredScore}) {
    submission { ...Submission }
  }
}
''' + fragments
typed = '''mutation WhatIf($input: UpdateSubmissionStudentEnteredScoreInput!) {
  save:updateSubmissionStudentEnteredScore(input:$input) {
    __typename submission { _id id __typename whatIf:studentEnteredScore updatedAt score }
    errors { attribute message __typename }
  }
}'''
sid = S['submission']
relay = base64.b64encode(f'Submission-{sid}'.encode()).decode()
for role in ['teacher_pid','student_pid','outsider_pid','logged_out']:
    for label,key,score in [('actual',sid,14.25),('missing',99999999,0),('invalid','!',-2),('relay',relay,8),('zero',str(sid),0)]:
        data = {'submissionId':key,'enteredScore':score}
        CASES.append((label+'-typed-'+role,None,typed,{'input':data},S.get(role),'w'))
        if label in ['actual','missing']:
            CASES.append((label+'-ui-'+role,None,ui,dict(data,courseID=S['course']),S.get(role),'w'))
    CASES.append(('same-'+role,None,'''mutation Save {
      updateSubmissionStudentEnteredScore(input:{submissionId:%s, enteredScore:1.25}) {
        submission { studentEnteredScore updatedAt } errors { message }
      }
    }''' % sid,{},S.get(role),'w','UPDATE submissions SET student_entered_score=1.25 WHERE id=%d' % sid))
