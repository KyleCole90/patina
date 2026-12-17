"""DiscussionThreadContainer and SplitScreenParent read state."""
from pathlib import Path
import base64,re
CASES=[]
compare_reports=True
ui = Path('ui/features/discussion_topics_post/graphql/Mutations.js').read_text()
mutation = ui.split('export const UPDATE_DISCUSSION_THREAD_READ_STATE = gql`')[1].split('${DiscussionEntry.fragment}')[0]
src=Path("rust/crates/web-graphql/src/routes/graphql/ops_wave7.rs").read_text()
def fragments(variant):
    doc=src.split('const DOC_ENTRY_PARTICIPANT_'+variant+': &str = r#"')[1].split('"#;')[0]
    return doc[doc.index('fragment AnonymousUser'):]
full=mutation+fragments('PLAIN')
apollo=mutation.replace('...AnonymousUser','...AnonymousUser __typename').replace('...DiscussionEntry','...DiscussionEntry __typename').replace('discussionEntry {','__typename discussionEntry {')+fragments('APOLLO')
basic='''mutation Thread($input:UpdateDiscussionThreadReadStateInput!){
  result:updateDiscussionThreadReadState(input:$input) {
    __typename errors {attribute message}
    root:discussionEntry { id _id message entryParticipant { read forcedReadState }
      rootEntryParticipantCounts {unreadCount repliesCount} }
    aliases:discussionEntry { author {person:shortName} }
  }
}'''
eid=S['extra']['DiscussionEntry']
tid=S['topic']
uid=S['student_id']
account=S['root']
entries=f"""INSERT INTO discussion_entries(id,message,discussion_topic_id,user_id,parent_id,root_entry_id,depth,workflow_state,root_account_id,created_at,updated_at)
VALUES (940071,'First',{tid},{uid},{eid},{eid},2,'active',{account},'2026-01-01','2026-01-01'),
(940072,'Second',{tid},{uid},940071,{eid},3,'active',{account},'2026-01-01','2026-01-01'),
(940073,'Deleted',{tid},{uid},{eid},{eid},2,'deleted',{account},'2026-01-01','2026-01-01'),
(940074,'Unrelated',{tid},{uid},NULL,NULL,1,'active',{account},'2026-01-01','2026-01-01');"""
read=f"""INSERT INTO discussion_entry_participants(discussion_entry_id,user_id,root_account_id,workflow_state,forced_read_state,read_at)
SELECT id,{uid},{account},'read',true,'2025-06-01' FROM discussion_entries WHERE discussion_topic_id={tid}
ON CONFLICT (discussion_entry_id,user_id) DO UPDATE SET workflow_state='read',forced_read_state=true,read_at='2025-06-01';"""
for role in ['student_pid','teacher_pid','outsider_pid','admin_pid','logged_out']:
    for name,doc,id,state,sql in [
        ('ui',full,eid,True,entries),('apollo',apollo,eid,False,entries+read),
        ('read',basic,eid,True,entries),('unread',basic,eid,False,entries+read),
        ('reread',basic,eid,True,entries+read),('reply',basic,940071,True,entries),
        ('deleted',basic,940073,True,entries),('missing',basic,9200000,True,''),
        ('invalid',basic,'!',False,''),('relay',basic,base64.b64encode(f'DiscussionEntry-{eid}'.encode()).decode(),True,'')]:
        vars={'discussionEntryId':id,'read':state}
        CASES.append(('thread-'+name+'-'+role,None,doc,{'input':vars} if doc==basic else vars,S.get(role),'w',sql))
