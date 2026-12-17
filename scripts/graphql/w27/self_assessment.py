"""RubricAssignment's mutation, including the eligibility checks that precede the save."""
from pathlib import Path
CASES = []
compare_reports = True
source = Path('ui/shared/rubrics/react/RubricAssignment/queries/index.tsx').read_text()
ui = source.split('const SET_RUBRIC_SELF_ASSESSMENT = gql`')[1].split('`')[0]
doc = '''mutation Change($input:SetRubricSelfAssessmentInput!) {
  change:setRubricSelfAssessment(input:$input) { __typename errors {message attribute} }
}'''
cid,aid,root = S['course'],S['assignment'],S['root']
rid,sid,group = S['extra']['Rubric'],S['submission'],S['extra']['GroupSet']
flags = f"""INSERT INTO feature_flags (context_type,context_id,feature,state,created_at,updated_at) VALUES
('Account',{root},'rubric_self_assessment','on',now(),now()),
('Course',{cid},'assignments_2_student','on',now(),now()),
('Course',{cid},'enhanced_rubrics','on',now(),now())
ON CONFLICT (context_type,context_id,feature) DO UPDATE SET state=excluded.state;"""
assoc = f"""INSERT INTO rubric_associations(id,rubric_id,association_id,association_type,
context_id,context_type,root_account_id,purpose,workflow_state,created_at,updated_at)
VALUES (951881,{rid},{aid},'Assignment',{cid},'Course',{root},'grading','active','2026-02-01','2026-02-01');
UPDATE submissions SET cached_due_date=NULL WHERE assignment_id={aid};"""
assessed = f"""INSERT INTO rubric_assessments (rubric_id,rubric_association_id,artifact_id,artifact_type,
assessment_type,created_at,updated_at) VALUES({rid},951881,{sid},'Submission','self_assessment','2026-03-01','2026-03-01');"""
base = flags+assoc
for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label,query,key,value,sql in [
        ('ui',ui,aid,True,base), ('disable',doc,aid,False,base+f'UPDATE assignments SET rubric_self_assessment_enabled=true WHERE id={aid}'),
        ('same',doc,aid,False,base), ('missing',doc,951883,True,base), ('invalid',doc,'!',True,base),
        ('disabled',ui,aid,True,flags.replace("'on'","'off'")+assoc),
        ('missing-association',ui,aid,True,flags), ('assessed',ui,aid,True,base+assessed),
        ('due',ui,aid,True,base+f"UPDATE submissions SET cached_due_date='2026-05-04 12:00:00' WHERE id={sid}"),
        ('group',ui,aid,True,base+f'UPDATE assignments SET group_category_id={group} WHERE id={aid}'),
        ('discussion',ui,aid,True,base+f"UPDATE assignments SET submission_types='discussion_topic' WHERE id={aid};UPDATE discussion_topics SET assignment_id={aid} WHERE id={S['topic']}"),
        ('quiz',ui,aid,True,base+f"UPDATE assignments SET submission_types='online_quiz' WHERE id={aid};UPDATE quizzes SET assignment_id={aid} WHERE id={S['extra']['Quiz']}"),
        ('no-sis',ui,aid,True,base+f'UPDATE assignments SET sis_source_id=NULL WHERE id={aid}'),
    ]:
        args = dict(assignmentId=key,enabled=value) if query==ui else dict(input=dict(assignmentId=key,rubricSelfAssessmentEnabled=value))
        CASES.append(('self-'+label+'-'+role,None,query,args,S.get(role),'w',sql))
