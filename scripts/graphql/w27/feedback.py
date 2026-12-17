"""BaseAiFeedback handles authorization and feature errors before calling Cedar."""
from base64 import b64encode
CASES = []
compare_reports = True
doc = '''mutation SubmitAutoGradeFeedback($input:SubmitAutoGradeFeedbackInput!){
    change:submitAutoGradeFeedback(input:$input) {responseId errors {attribute message}}}'''
cid = S['course']
flag = f"""INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
VALUES ('Course',{cid},'project_lhotse','on',now(),now())
ON CONFLICT(context_type,context_id,feature) DO UPDATE SET state=excluded.state;"""
for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label,key,sql in [
        ('basic',cid,''),('enabled',cid,flag),('disabled',cid,flag.replace("'on'","'off'")),
        ('relay',b64encode(f'Course-{cid}'.encode()).decode(),''),
        ('wrong',b64encode(f'User-{cid}'.encode()).decode(),''),('invalid','!',''),('missing',951888,'')]:
        args = dict(courseId=key,responseId='test',feedbackType='positive',comment='Example')
        CASES.append(('feedback-'+label+'-'+role,None,doc,dict(input=args),S.get(role),'w',sql))
