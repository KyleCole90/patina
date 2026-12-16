"""AssignmentTeacher's create, update and delete peer review rules."""
import base64
from pathlib import Path

CASES = []
compare_reports = True
source = Path('ui/shared/assignments/graphql/teacher/Mutations.ts').read_text()
def document(action):
    return source.split('export const '+action+'_ALLOCATION_RULE_MUTATION = gql`')[1].split('`')[0]
update = document('UPDATE')
delete = document('DELETE')
create = document('CREATE')
extra = '''mutation EditRule($input: UpdateAllocationRuleInput!) {
  change:updateAllocationRule(input:$input) {
    __typename
    rules:allocationRules {
      id _id __typename createdAt updatedAt courseId assignmentId workflowState
      mustReview reviewPermitted appliesToAssessor
      from:assessor { _id id name __typename } to:assessee { id name }
    }
    allocationErrors { assignmentId __typename attribute attributeId message }
    errors { attribute message }
  }
}'''
rid = 920000
student = S['student_id']
other, third = 920001, 920002
relay = base64.b64encode(f'AllocationRule-{rid}'.encode()).decode()
course, assignment, root = S['course'], S['assignment'], S['root']
users = ''.join(f"""
INSERT INTO users (id,name,sortable_name,uuid,workflow_state,created_at,updated_at)
VALUES ({uid},'Peer {uid}','Peer {uid}','peer-{uid}','registered',now(),now());
INSERT INTO enrollments (user_id,course_id,type,uuid,workflow_state,role_id,course_section_id,root_account_id,created_at,updated_at)
VALUES ({uid},{course},'StudentEnrollment','enroll-{uid}','active',(SELECT role_id FROM enrollments WHERE id={S['enrollment']}),{S['section']},{root},now(),now());
INSERT INTO enrollment_states (enrollment_id,state,state_is_current,restricted_access,access_is_current,lock_version,updated_at,root_account_id)
SELECT id,'active',true,false,true,1,now(),root_account_id FROM enrollments WHERE user_id={uid} AND course_id={course};
""" for uid in [other, third])
flag = f"""INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
VALUES ('Account',{root},'peer_review_allocation_and_grading','on',now(),now())
ON CONFLICT (context_type,context_id,feature) DO UPDATE SET state='on';"""
def rule(key, assessor, assessee):
    return f"""INSERT INTO allocation_rules
    (id,assignment_id,course_id,root_account_id,assessor_id,assessee_id,workflow_state,created_at,updated_at)
    VALUES ({key},{assignment},{course},{root},{assessor},{assessee},'active','2026-01-01','2026-01-01');"""
seed = users + flag + rule(rid, student, other)
reverse = rule(rid+1, other, student)
pair = dict(assessorIds=[student], assesseeIds=[other])
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    def add(label, doc, data, sql=seed):
        CASES.append((label+'-'+role,None,doc,{'input':data},S.get(role),'w',sql))
    add('create',create,dict(pair,assignmentId=assignment,reciprocal=True),users+flag)
    add('existing',create,dict(pair,assignmentId=assignment,appliesToAssessor=False))
    add('invalid',create,dict(pair,assignmentId=assignment,assesseeIds=[student]))
    for label,changes in [
        ('edit',{'mustReview':False,'reviewPermitted':False}),
        ('reverse',{'assessorIds':[other],'assesseeIds':[student]}),
        ('same',{}),('reciprocal',{'reciprocal':True}),
        ('many',{'assesseeIds':[other,third]}),
        ('inverse',{'appliesToAssessor':False,'assessorIds':[student,third]}),
        ('invalid-second',{'mustReview':False,'assesseeIds':[other,student]}),
        ('missing',{'ruleId':99999999}),('empty',{'assessorIds':[]}),
        ('too-many',{'reciprocal':True,'assesseeIds':[other,third]}),
        ('bad-assessor',{'assessorIds':[S['teacher_id']]}),
        ('invalid-id',{'ruleId':'!'})]:
        add(label,update,dict(dict(pair,ruleId=rid),**changes))
    add('reuse',extra,dict(pair,ruleId=relay,reciprocal=True),seed+reverse)
    add('conflict',extra,dict(ruleId=rid,assessorIds=[other],assesseeIds=[student]),seed+reverse)
    add('disabled',update,dict(pair,ruleId=rid),seed.replace("'on'","'off'"))
    add('delete',delete,{'ruleId':relay})
    add('stale-delete',delete,{'ruleId':rid},seed+f"UPDATE enrollment_states SET state='inactive' WHERE enrollment_id IN (SELECT id FROM enrollments WHERE user_id={other});")
    add('self-delete',delete,{'ruleId':rid},seed+f"UPDATE allocation_rules SET assessee_id={student} WHERE id={rid};")
    add('deleted',delete,{'ruleId':rid},seed+"UPDATE allocation_rules SET workflow_state='deleted';")
    add('disabled-delete',delete,{'ruleId':rid},seed.replace("'on'","'off'"))
