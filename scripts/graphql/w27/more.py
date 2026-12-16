# Run with w22/probe.py after more.rb and --snap.
compare_reports = True
import base64
CASES = []
for kind, row in S['extra'].items():
    for role in ['teacher_pid','student_pid','outsider_pid','logged_out']:
        CASES.append((kind+'-'+role,None,'query NodeProbe($id: ID!) { node(id: $id) { __typename id } }',{'id':base64.b64encode(f'{kind}-{row}'.encode()).decode()},S.get(role),'w'))
for kind, model in [('AssignmentGroup','AssignmentGroup'),('Term','EnrollmentTerm'),('GroupSet','GroupCategory'),('Course','Course'),('Section','CourseSection'),('Group','Group'),('Assignment','Assignment')]:
    for role in ['teacher_pid','outsider_pid']:
        CASES.append((kind+'-sis-'+role,None,'query NodeProbe($id: ID!) { node(id: $id) { __typename id } }',{'id':base64.b64encode(f'{kind}BySis-sis-{model}'.encode()).decode()},S.get(role),'w'))
for role in ['teacher_pid','student_pid','outsider_pid','logged_out']:
    CASES.append(('direct-'+role, None, '''
      query Direct($group: String!, $term: ID!, $outcome: ID!, $folder: ID!) {
        assignmentGroup(sisId: $group) { id _id __typename }
        term(id: $term) { id _id __typename }
        learningOutcome(id: $outcome) { id _id __typename }
        folder(id: $folder) { id _id __typename }
        course(sisId: "sis-Course") { name courseCode }
      }''', {'group':'sis-AssignmentGroup', 'term':S['extra']['Term'],
             'outcome':S['extra']['LearningOutcome'], 'folder':S['folder']}, S.get(role), 'w'))
    for kind in ['GroupSet','GradingPeriod','AssignmentGroup','PostPolicy','Term','Progress']:
        CASES.append((kind+'-fragment-'+role, 'ops_inbox_outcomes.rs', 'DOC_OUTCOMES_CHILD_GROUPS_APOLLO',
                      {'type':kind,'id':str(S['extra'][kind])},S.get(role),'w'))
for role in ['teacher_pid', 'student_pid', 'outsider_pid', 'logged_out']:
    CASES.append(('settings-'+role, None, '''query Settings {
      myInboxSettings { _id __typename userId useSignature signature useOutOfOffice outOfOfficeSubject
                        outOfOfficeMessage outOfOfficeFirstDate outOfOfficeLastDate }
      again: myInboxSettings { _id userId }
      internalSetting(name: "graphql.test") { id }
    }''', {}, S.get(role), 'w'))
for kind in ['AbstractAssignment', 'SubmissionByAssignmentAndUser', 'SubmissionByAssignmentAndAnonymousId',
             'MyInboxSettings', 'PeerReviewSubAssignment', 'SubAssignment']:
    CASES.append((kind+'-teacher_pid',None,'query NodeProbe($id: ID!) { node(id: $id) { __typename id } }',
                  {'id':base64.b64encode(f'{kind}-{S["teacher_id"]}'.encode()).decode()},S['teacher_pid'],'w'))
