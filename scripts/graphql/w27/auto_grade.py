"""AutoGradeEligibilityHelper reports assignment errors before submission errors."""
from base64 import b64encode
CASES = []
compare_reports = True
doc = '''mutation AutoGradeSubmission($input:AutoGradeSubmissionInput!) {
  grade:autoGradeSubmission(input:$input) {error progress{id tag state} errors{message}}
}'''
cid,aid,root = S['course'],S['assignment'],S['root']
rid,sid,fid,uid = S['extra']['Rubric'],S['submission'],S['file'],S['student_id']
assoc = f"""INSERT INTO rubric_associations(id,rubric_id,association_id,association_type,
context_id,context_type,root_account_id,purpose,workflow_state,created_at,updated_at)
VALUES (951881,{rid},{aid},'Assignment',{cid},'Course',{root},'grading','active','2026-02-01','2026-02-01');"""
def essay(expr,kind='online_text_entry'):
    return f"UPDATE submissions SET attempt=1, submission_type='{kind}',body={expr},body_word_count=NULL WHERE id={sid};"
def rubric(label,desc,outcome=''):
    return assoc+f"""UPDATE rubrics SET data='---
- :description: {label}
  {outcome}
  :ratings:
  - :description: Excellent
    :long_description: {desc}
' WHERE id={rid};"""
def enable(feature):
    return f"""INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
SELECT 'Account',value::bigint,'{feature}','on',now(),now() FROM settings WHERE name='site_admin_account_id'
ON CONFLICT(context_type,context_id,feature) DO UPDATE SET state=excluded.state;"""
link = f"""UPDATE submissions SET attachment_ids='{fid}' WHERE id={sid};
UPDATE attachments SET context_type='User',context_id={uid}, user_id={uid},word_count=15,content_type='application/pdf' WHERE id={fid};
INSERT INTO attachment_associations(attachment_id,context_type,context_id,root_account_id,created_at,updated_at)
VALUES ({fid},'Submission',{sid},{root},now(),now()) ON CONFLICT DO NOTHING;"""
cached = f"""INSERT INTO submission_texts(submission_id,attachment_id,root_account_id,text,attempt,contains_images,created_at,updated_at,submission_type)
VALUES ({sid},{fid},{root},repeat('z',13501),1,false,now(),now(),'online_upload');"""
upload = essay('NULL','online_upload')
pdf = upload+link
enabled = pdf+enable('grading_assistance_file_uploads')
normal = essay("'<p>One two three four five.</p>'")
for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label,key,sql in [
        ('basic',sid,''), ('essay',sid,normal), ('short',sid,essay("'<p>One two!</p>'")),
        ('tags',sid,essay("'<p>One t<i>wo</i><br/>three,four;five</p>'")),
        ('blank',sid,essay("'  '")), ('invalid-type',sid,essay('NULL','online_url')),
        ('long',sid,essay("repeat('x',13501)")), ('description',sid,normal+f"UPDATE assignments SET description=repeat('x',13501) WHERE id={aid};"),
        ('rating',sid,normal+rubric('Grade','')), ('outcome',sid,normal+rubric('Grade','',':learning_outcome_id: 1')),
        ('limits',sid,normal+rubric('G'*1001,'E'*1001)), ('upload',sid,upload),
        ('pdf',sid,pdf), ('cached',sid,enabled+cached), ('extract',sid,enabled),
        ('png',sid,pdf+f"UPDATE attachments SET content_type='image/png',word_count=2 WHERE id={fid};"),
        ('relay',b64encode(f'Submission-{sid}'.encode()).decode(),normal),
        ('wrong',b64encode(f'User-{sid}'.encode()).decode(),''), ('invalid','!',''), ('missing',951888,'')]:
        CASES.append(('grade-'+label+'-'+role,None,doc,dict(input=dict(submissionId=key)),S.get(role),'w',sql))
