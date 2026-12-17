"""SpeedGrader links with a selected group or an anonymous submission."""
import base64
CASES=[]
compare_reports=True
doc='''mutation Filter($input:UpdateGradebookGroupFilterInput!) {
    filter:updateGradebookGroupFilter(input:$input){
        __typename groupName reasonForChange errors{attribute message}
    }
}'''
cid,aid,uid,gid=S['course'],S['assignment'],S['teacher_id'],S['group']
anon=f"UPDATE submissions SET anonymous_id='gx5qa' WHERE id={S['submission']};"
empty=f"""INSERT INTO groups(id,name,uuid,context_type,context_id,account_id,root_account_id,workflow_state,created_at,updated_at)
 VALUES (930871,'Empty','gx-930871','Course',{cid},{S['root']},{S['root']},'available','2026-01-01','2026-01-01');"""
def select(*ids):
    values=''.join(f"  - '{i}'\n" for i in ids)
    return f"""UPDATE users SET preferences='---
:gradebook_settings: :external
' WHERE id={uid};
INSERT INTO user_preference_values(user_id,key,sub_key,value) VALUES({uid},'gradebook_settings',
    (SELECT (COALESCE((SELECT id FROM switchman_shards WHERE "default" LIMIT 1),0)*10000000000000+{cid})::text),
    $$---
filter_rows_by:
  section_ids:
  - '32'
  student_group_ids:
{values}$$) ON CONFLICT (user_id,key,sub_key) DO UPDATE SET value=EXCLUDED.value;"""
def relay(kind,id):
    return base64.b64encode(f"{kind}-{id}".encode()).decode()
for role in ['teacher_pid','admin_pid','student_pid','outsider_pid','logged_out']:
    for label,extra,sql in [
        ('default',{},''),('link',{'anonymousId':'gx5qa'},anon),
        ('empty',{},empty+select(930871)),('same',{'anonymousId':'gx5qa'},anon+select(gid)),
        ('multiple',{'anonymousId':'gx5qa'},anon+empty+select(gid,930871)),
        ('moderator',{},f"UPDATE group_memberships SET moderator=true WHERE group_id={gid};"),
        ('removed',{'anonymousId':'gx5qa'},anon+select(gid)+f"DELETE FROM group_memberships WHERE group_id={gid};"),
        ('missing-student',{'anonymousId':'no-such'},''),
        ('missing-course',{'courseId':9999999},''),('bad',{'assignmentId':'!'},''),
        ('missing-assignment',{'assignmentId':9999999,'anonymousId':'gx5qa'},anon),
        ('relay',{'assignmentId':relay('Assignment',aid),'courseId':relay('Course',cid)},'')]:
        values={'courseId':cid,'assignmentId':aid,**extra}
        CASES.append(('filter-'+label+'-'+role,None,doc,{'input':values},S.get(role),'w',sql))
