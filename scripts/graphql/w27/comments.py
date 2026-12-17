"""SpeedGrader's two comment mutations and callback variations."""
from base64 import urlsafe_b64encode
CASES=[]
compare_reports=True
sid,teacher,student,root,course=S['submission'],S['teacher_id'],S['student_id'],S['root'],S['course']
cid=941221
relay=urlsafe_b64encode(f'SubmissionComment-{cid}'.encode()).decode().rstrip('=')
for action in ('DeleteSubmissionComment','PostDraftSubmissionComment'):
    name=action[:1].lower()+action[1:]
    ui=f'''mutation {action}($submissionCommentId: ID!) {{
    __typename
    {name}(input: {{submissionCommentId: $submissionCommentId}}) {{
      submissionComment {{
        _id id comment read draft
        author {{ _id id name }}
      }}
    }}
  }}'''
    detailed=ui.replace('submissionComment {','__typename errors { attribute message } result:submissionComment { __typename htmlComment createdAt updatedAt attempt submissionId mediaCommentId')
    for role in ['teacher_pid','student_pid','admin_pid','outsider_pid','logged_out']:
        for label,author,draft,ident,extra in [
            ('ui',teacher,True,cid,''),('student',student,True,cid,''),
            ('published',teacher,False,cid,''),('published-student',student,False,cid,''),
            ('relay',teacher,True,relay,''),('bad',teacher,True,'!',''),('absent',teacher,True,944444,''),
            ('html',teacher,True,cid,f"UPDATE submissions SET posted_at='2026-01-02' WHERE id={sid}"),
            ('hidden',teacher,True,cid,f"UPDATE submission_comments SET hidden=true WHERE id={cid}"),
            ('moderated',teacher,True,cid,f"UPDATE assignments SET moderated_grading=true WHERE id={S['assignment']}"),
            ('valid-moderated',teacher,True,cid,f"UPDATE assignments SET moderated_grading=true,grader_count=2 WHERE id={S['assignment']}"),
            ('moderated-saved',teacher,False,cid,f"UPDATE assignments SET moderated_grading=true WHERE id={S['assignment']}"),
            ('viewed',teacher,True,cid,f"INSERT INTO viewed_submission_comments(user_id, submission_comment_id, viewed_at) VALUES({teacher},{cid},'2026-01-02')")]:
            sql=f"""INSERT INTO submission_comments (id,submission_id,author_id,author_name,comment,created_at,updated_at,context_type,context_id,root_account_id,workflow_state,draft,hidden,anonymous,attempt,cached_attachments)
            SELECT {cid},{sid},{author},short_name,'<p>Read &amp; revise</p>','2026-01-01','2026-01-01','Course',{course},{root},'active',{draft},false,false,1,E'--- []\\n' FROM users WHERE id={author};""" + extra
            CASES.append((f'{name}-{label}-{role}',None,ui if label!='html' else detailed,{'submissionCommentId':ident},S.get(role),'w',sql))
