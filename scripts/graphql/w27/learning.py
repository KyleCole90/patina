"""Direct outcome reads and the fields used in SearchOutcomeAlignmentsQuery."""
import base64

CASES=[]
compare_reports=True
oid=S['extra']['LearningOutcome']
course=S['course']
root=S['root']
base='''id _id __typename title description displayName contextId contextType vendorGuid
    createdAt updatedAt canEdit assessed masteryPoints pointsPossible calculationMethod calculationInt'''
ratings='ratings { __typename description points mastery color }'
query='''query Outcome($id: ID!,$context: ID!,$kind:String!) {
  item:learningOutcome(id:$id) {
    '''+base+' '+ratings+'''
    canArchive(contextId:$context,contextType:$kind)
    isImported(targetContextId:$context,targetContextType:$kind)
    friendlyDescription(contextId:$context,contextType:$kind) {
      id _id contextId contextType learningOutcomeId description workflowState
    }
    alignments(contextId:$context,contextType:$kind) {
      __typename _id title createdAt updatedAt contentId contentType contextId contextType learningOutcomeId
      assignmentContentType assignmentWorkflowState url moduleId moduleName moduleUrl
      moduleWorkflowState quizItems { _id title } alignmentsCount
    }
  }
}'''
def flag(feature, state, context=root):
    return f"""INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
    VALUES ('Account',{context},'{feature}','{state}',now(),now())
    ON CONFLICT (context_type,context_id,feature) DO UPDATE SET state='{state}';"""
improved=flag('improved_outcomes_management','on')
aligned=improved+f"""INSERT INTO content_tags
    (content_id,content_type,context_id,context_type,tag_type,title,learning_outcome_id,workflow_state,root_account_id,created_at,updated_at)
    VALUES ({S['assignment']},'Assignment',{course},'Course','learning_outcome','Aligned assignment',{oid},'active',{root},'2026-01-03','2026-01-04');"""
friendly=improved+flag('outcomes_friendly_description','on','(SELECT id FROM accounts WHERE root_account_id=0 AND id>0 AND id<>'+str(root)+' ORDER BY id LIMIT 1)')+f"""
    INSERT INTO outcome_friendly_descriptions (learning_outcome_id,context_type,context_id,description,workflow_state,root_account_id,created_at,updated_at)
    VALUES ({oid},'Account',{root},'Friendly','active',{root},now(),now());"""
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    for name,kind,key,pre in [('course','Course',course,''),('account','Account',root,improved),
        ('missing','Course',9990000,''),('other','School',root,''),('aligned','Course',course,aligned),
        ('friendly','Course',course,friendly),('scale','Course',course,flag('account_level_mastery_scales','on')),
        ('noscale','Course',course,flag('account_level_mastery_scales','off'))]:
        CASES.append((name+'-'+role,None,query,dict(id=oid,kind=kind,context=key),S.get(role),'w',pre))
    relay=base64.b64encode(f'LearningOutcome-{oid}'.encode()).decode()
    CASES.append(('relay-'+role,None,'''query Detail($id: ID!) {
      node(id:$id) { ... on LearningOutcome { '''+base+' '+ratings+''' } }
    }''',dict(id=relay),S.get(role),'w'))
    CASES.append(('rating-id-'+role,None,'''query Ratings($id: ID!) {
      learningOutcome(id:$id) { title ratings { _id points } }
    }''',dict(id=oid),S.get(role),'w'))
