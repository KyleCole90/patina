"""GradebookSettingsModal, GradingStatusMutations and sticker mutations."""
from pathlib import Path
import base64

CASES=[]
compare_reports=True
def document(path,name):
    return Path(path).read_text().split('export const '+name+' = gql`')[1].split('`')[0]
status=document('ui/features/account_grading_settings/graphql/mutations/GradingStatusMutations.ts','UPSERT_STANDARD_GRADING_STATUS_MUTATION')
policy=document('ui/features/gradebook/react/default_gradebook/PostPolicies/PostPolicyApi.ts','SET_COURSE_POST_POLICY_MUTATION')
sticker='''mutation Set($input: UpdateSubmissionStickerInput!) {
    edit:updateSubmissionSticker(input:$input){
        __typename submission { id _id __typename anonymousId sticker } errors { attribute message }
    }
}'''
cid,aid,sid,root=S['course'],S['assignment'],S['submission'],S['root']
def flag(kind,context,name,state):
    return f"""INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
    VALUES ('{kind}',{context},'{name}','{state}',now(),now())
    ON CONFLICT (context_type,context_id,feature) DO UPDATE SET state='{state}';"""
site="(SELECT id FROM accounts WHERE name='Site Admin' LIMIT 1)"
enabled=flag('Account',site,'custom_gradebook_statuses','on')
existing=enabled+f"""INSERT INTO standard_grade_statuses(id,root_account_id,status_name,color,hidden,created_at,updated_at)
 VALUES (930001,{root},'late','#bbb',false,'2026-01-01','2026-01-01');"""
stick=f"UPDATE submissions SET anonymous_id='gx5qa' WHERE id={sid};"
stick_on=stick+flag('Course',cid,'submission_stickers','on')
manual=f"UPDATE post_policies SET post_manually=true WHERE course_id={cid};"
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    def add(name,doc,vars,pre=''):
        CASES.append((name+'-'+role,None,doc,vars,S.get(role),'w',pre))
    for name,values,pre in [
        ('create',{},enabled),('off',{},flag('Account',site,'custom_gradebook_statuses','off')),
        ('edit',{'id':930001},existing),('noop',{'id':930001,'color':'#bbb'},existing),
        ('duplicate',{},existing),('missing',{'id':930002},existing),('mismatch',{'id':930001,'name':'extended'},existing),
        ('invalid',{'name':'retired'},enabled),('blank',{'color':'','name':''},enabled),
        ('short',{'color':'#FDA'},enabled),('bad',{'color':'#12345q'},enabled),('long',{'color':'#00000000'},enabled)]:
        add('standard-'+name,status,{'name':'late','color':'#1122Aa',**values},pre)
    for name,values,pre in [
        ('create',{'sticker':'apple'},stick_on),('off',{'sticker':'apple'},stick+flag('Course',cid,'submission_stickers','off')),
        ('clear',{'sticker':None},stick_on+f"UPDATE submissions SET sticker='apple' WHERE id={sid};"),
        ('noop',{'sticker':'apple'},stick_on+f"UPDATE submissions SET sticker='apple' WHERE id={sid};"),
        ('missing',{'sticker':'apple','anonymousId':'other'},stick_on),('omitted',{},stick_on),('bad',{'sticker':'not_a_sticker'},stick_on)]:
        add('sticker-'+name,sticker,{'input':{'anonymousId':'gx5qa','assignmentId':aid,**values}},pre)
    for name,key,choice,pre in [
        ('manual',cid,True,''),('same',cid,True,manual),('auto',cid,False,manual),('missing',929999,True,''),
        ('relay',base64.b64encode(f'Course-{cid}'.encode()).decode(),True,''),
        ('anonymous',cid,True,f"UPDATE assignments SET anonymous_grading=true WHERE id={aid};"),
        ('moderated',cid,True,f"UPDATE assignments SET moderated_grading=true WHERE id={aid};"),
        ('absent',cid,False,f'DELETE FROM post_policies WHERE course_id={cid};')]:
        add('post-'+name,policy,{'courseId':key,'postManually':choice},pre)
