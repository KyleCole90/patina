"""Subsets of StudentContextCard, including repeated aliases and failures."""
CASES = []
compare_reports = True
declaration='query Card($courseId:ID!, $studentId:ID!)'
sections={
    'basic':'{ c:course(id:$courseId){name} profile:legacyNode(type:User,_id:$studentId){...on User{ _id shortName }} }',
    'reverse':'{ profile:legacyNode(type:User,_id:$studentId){...on User{ _id e:enrollments(courseId:$courseId){state} }} c:course(id:$courseId){name} }',
    'ordered':'{ c:course(id:$courseId){name} profile:legacyNode(type:User,_id:$studentId){...on User{ _id e:enrollments(courseId:$courseId){state} }} }',
    'repeated':'{ c:course(id:$courseId){name} d:course(id:$courseId){name} profile:legacyNode(type:User,_id:$studentId){...on User{ _id }} }',
    'mixed':'{ a:legacyNode(type:User,_id:$studentId){...on User{ _id }} b:legacyNode(type:User,_id:$studentId){...on User{ e:enrollments(courseId:$courseId){state} }} }',
    'repeated-nested':'{ profile:legacyNode(type:User,_id:$studentId){...on User{ _id e:enrollments(courseId:$courseId){state} x:enrollments(courseId:$courseId){state} }} }',
    'fragment':'{ ...B ...A } fragment A on Query { c:course(id:$courseId){name} } fragment B on Query { profile:legacyNode(type:User,_id:$studentId){...on User{ _id e:enrollments(courseId:$courseId){state} }} }',
    'skipped':'{ c:course(id:$courseId){name} profile:legacyNode(type:User,_id:$studentId){...on User{ _id e:enrollments(courseId:$courseId) @skip(if:true){state} }} }',
}
for role in ['teacher_pid','student_pid','outsider_pid','logged_out']:
    for name,fields in sections.items():
        for label,cid in [('valid',S['course']),('invalid','!')]:
            CASES.append((name+'-'+label+'-'+role,None,declaration+fields,{'courseId':cid,'studentId':S['student_id']},S.get(role),'w',''))

# GetAssignments and GetCourseModulesForPeerReviews only ask for
# Assignment fields. Keep the concrete type of other module items.
import base64
extra = f"""INSERT INTO content_tags
(content_type,context_type,context_id,title,url,created_at,updated_at,tag_type,context_module_id,position,indent,workflow_state,root_account_id)
VALUES ('ExternalUrl','Course',{S['course']},'Site','https://example.org','2026-01-01','2026-01-01',
 'context_module',{S['module']},2,0,'active',{S['root']}),
 ('ContextModuleSubHeader','Course',{S['course']},'Section',NULL,'2026-01-01','2026-01-01',
 'context_module',{S['module']},3,0,'active',{S['root']});"""
assignments = '''query Items($courseID: ID!, $gradingPeriodID: ID, $studentId: ID!, $after: String) {
 legacyNode(_id:$courseID,type:Course) {
    ... on Course {
        assignmentsConnection(filter:{gradingPeriodId:$gradingPeriodID,userId:$studentId},after:$after){
           nodes { modules { moduleItems {content { kind:__typename ... on Assignment { _id name } }} } }
        }
    }
 }
}'''
modules = '''query Modules($courseId:ID!, $cursor:String) {
 course(id:$courseId) {
    modulesConnection(first:100,after:$cursor){
       nodes { moduleItems { content { kind:__typename ... on Assignment { _id name } } } }
    }
 }
}'''
node = '''query History($submissionID:ID!) {
 node(id:$submissionID) {
    kind:__typename
    ... on Submission {
      submissionHistoriesConnection(filter:{includeCurrentSubmission:false},first:100) { nodes { __typename } }
    }
 }
}'''
for role in ['teacher_pid','student_pid','outsider_pid','logged_out']:
    for label,query,vars,sql in [
        ('assignments',assignments,{'courseID':S['course'],'studentId':S['student_id']},extra),
        ('modules',modules,{'courseId':S['course']},extra),
        ('other-type',node,{'submissionID':base64.b64encode(f"User-{S['student_id']}".encode()).decode()},''),
    ]:
        CASES.append((label+'-'+role,None,query,vars,S.get(role),'w',sql))
