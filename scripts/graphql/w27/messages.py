"""Inbox client deletion affects only the current participant's copies."""
import base64
from pathlib import Path
ui=Path('ui/features/inbox/graphql/Mutations.js').read_text().split('export const DELETE_CONVERSATION_MESSAGES = gql`')[1].split('`')[0]
wide='''mutation Delete($input: DeleteConversationMessagesInput!) {
    __typename removed:deleteConversationMessages(input:$input){
        __typename deleted:conversationMessageIds errors{attribute message}
    }
}'''
CASES=[]
compare_reports=True
cid,tid,sid,root=S['conversation'],S['teacher_id'],S['student_id'],S['root']
seed=f"""INSERT INTO conversations(id,subject,root_account_ids) VALUES(910004,'Other','{root}');
INSERT INTO conversation_messages(id,conversation_id,author_id,body,created_at,generated,root_account_ids,has_attachments,has_media_objects,automated)
VALUES(910001,{cid},{tid},'First','2026-01-01',false,'{root}',false,false,false),
(910002,{cid},{sid},'Second','2026-01-02',false,'{root}',false,false,false),
(910003,{cid},{sid},'Event','2026-01-03',true,'{root}',false,false,false),
(910005,910004,{tid},'Other','2026-01-03',false,'{root}',false,false,false);
UPDATE conversation_participants SET message_count=2,last_message_at='2026-01-02',workflow_state='unread',
label='starred',root_account_ids='{root}' WHERE conversation_id={cid};
INSERT INTO conversation_message_participants(conversation_message_id,conversation_participant_id,user_id,workflow_state,root_account_ids)
SELECT m.id,p.id,p.user_id,'active','{root}' FROM conversation_participants p
JOIN conversation_messages m ON p.conversation_id=m.conversation_id WHERE p.conversation_id={cid};
"""
flag=f"""INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
VALUES('Account',{root},'restrict_student_access','on','2026-01-01','2026-01-01')
ON CONFLICT (context_type,context_id,feature) DO UPDATE SET state='on';"""
def relay(name,id):
    return base64.b64encode(f"{name}-{id}".encode()).decode()
for role in ['teacher_pid','student_pid','outsider_pid','admin_pid','logged_out']:
    for label,ids,pre in [
        ('first',[910001],''),('last',[910002],''),('all',[910002,910001],''),
        ('duplicate',[910001,910001],''),('generated',[910003],''),
        ('deleted',[910002],"UPDATE conversation_message_participants SET workflow_state='deleted',deleted_at='2026-01-03' WHERE conversation_message_id=910002;"),
        ('other',[910005],''),('mixed',[910002,910005],''),('missing',[910001,910999],''),
        ('restricted',[910001],flag),('empty',[],''),('bad',['!'],''),
        ('alias',[relay('ConversationMessage',910001)],''),('wrong',[relay('Conversation',cid)],'')]:
        use_alias=label in ('alias','mixed')
        vars={'ids':ids}
        CASES.append(('messages-'+label+'-'+role,None,wide if use_alias else ui,
                      {'input':vars} if use_alias else vars,S.get(role),'w',seed+pre))
