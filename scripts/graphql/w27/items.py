"""Read selections on the direct item and peer-review sub-assignment roots."""
from base64 import b64encode

CASES = []
compare_reports = True
mid, item, assignment, root = S['module'], S['extra']['ModuleItem'], S['assignment'], S['root']
peer = 941111
flag = f"""INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
VALUES ('Account',{root},'peer_review_allocation_and_grading','on',now(),now())
ON CONFLICT (context_type,context_id,feature) DO UPDATE SET state='on';"""
seed = f"""INSERT INTO assignments (id,context_id,context_type,root_account_id,assignment_group_id,type,title,
points_possible,position,parent_assignment_id,workflow_state,created_at,updated_at)
SELECT {peer},context_id,context_type,root_account_id,assignment_group_id,'PeerReviewSubAssignment','Peer points',
4,2,id,'published','2026-02-03','2026-02-05' FROM assignments WHERE id={assignment};"""
module = '__typename _id id name unlockAt position published createdAt updatedAt requirementCount requireSequentialProgress'
tag = '__typename id _id url moduleItemUrl createdAt updatedAt indent newTab published title position module { '+module+' }'
parent = '__typename _id id name htmlUrl state published courseId position createdAt updatedAt pointsPossible assignmentGroupId'
child = parent+' parentAssignmentId parentAssignment { '+parent+' }'
def relay(kind,key):
    return b64encode(f'{kind}-{key}'.encode()).decode()

for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label,field,ident,selection,pre in [
        ('module','moduleItem',item,tag,''),
        ('relay','moduleItem',relay('ModuleItem',item),tag,''),
        ('unpublished','moduleItem',item,tag,f"UPDATE content_tags SET workflow_state='unpublished' WHERE id={item}"),
        ('module-only','moduleItem',item,'module { '+module+' }',''),
        ('invalid','moduleItem','!',tag,''), ('missing','moduleItem',941119,tag,''),
        ('peer','peerReviewSubAssignment',peer,child,flag+seed),
        ('peer-relay','peerReviewSubAssignment',relay('PeerReviewSubAssignment',peer),child,flag+seed),
        ('disabled','peerReviewSubAssignment',peer,child,flag.replace("'on'","'off'")+seed),
        ('normal','peerReviewSubAssignment',assignment,child,flag),
        ('unknown','peerReviewSubAssignment',941119,child,flag)]:
        doc=f'query Item($id: ID!) {{ selected:{field}(id:$id) {{ {selection} }} }}'
        CASES.append(('items-'+label+'-'+role,None,doc,dict(id=str(ident)),S.get(role),'w',pre))
