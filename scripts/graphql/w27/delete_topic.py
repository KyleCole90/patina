"""DiscussionTopicContainer, including authorization and dependent records."""
from pathlib import Path
from base64 import b64encode
CASES = []
compare_reports = True
ui = Path('ui/features/discussion_topics_post/graphql/Mutations.js').read_text()
doc = ui.split('export const DELETE_DISCUSSION_TOPIC = gql`')[1].split('${Error.fragment}')[0]
doc += "fragment Error on ValidationError {attribute message}"
other = '''mutation Erase($id:ID!){result:deleteDiscussionTopic(input:{id:$id}){
  __typename removed:discussionTopicId errors {__typename attribute message}}}'''
tid,aid,gid,uid = S['topic'],S['assignment'],S['group'],S['student_id']
for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label,key,changes in [
        ('ui',tid,''), ('own',tid,f'user_id={uid}'),
        ('group',tid,f"context_type='Group',context_id={gid}"),
        ('assignment',tid,f'assignment_id={aid}'),
        ('announcement',tid,"type='Announcement'"), ('deleted',tid,"workflow_state='deleted'"),
        ('unpublished',tid,"workflow_state='unpublished'"),
        ('relay',b64encode(f'DiscussionTopic-{tid}'.encode()).decode(),''),
        ('wrong',b64encode(f'Assignment-{tid}'.encode()).decode(),''),
        ('missing',951888,''), ('invalid','!','')]:
        sql = f"UPDATE discussion_topics SET {changes} WHERE id={tid};" if changes else ''
        CASES.append(('delete-topic-'+label+'-'+role,None,doc if label=='ui' else other,dict(id=key),S.get(role),'w',sql))
