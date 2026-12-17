"""Management.js and group lookup with real child and outcome associations."""
import base64
from pathlib import Path

CASES = []
compare_reports = True
ui = Path('ui/shared/outcomes/graphql/Management.js').read_text().split('export const UPDATE_LEARNING_OUTCOME_GROUP = gql`')[1].split('`')[0]
course, root = S['course'], S['root']
oid = S['extra']['LearningOutcome']
pre = f"""
INSERT INTO learning_outcome_groups
 (id,context_type,context_id,title,learning_outcome_group_id,workflow_state,root_account_id,created_at,updated_at)
VALUES
 (920000,'Course',{course},'Root',NULL,'active',{root},'2026-01-01','2026-01-01'),
 (920001,'Course',{course},'Branch',920000,'active',{root},'2026-01-01','2026-01-01'),
 (920002,'Course',{course},'Other',920000,'active',{root},'2026-01-01','2026-01-01'),
 (920003,'Course',{course},'Leaf',920001,'active',{root},'2026-01-01','2026-01-01'),
 (920004,'Course',{course},'Deleted',920000,'deleted',{root},'2026-01-01','2026-01-01'),
 (920005,'Account',{root},'Account',NULL,'active',{root},'2026-01-01','2026-01-01');
INSERT INTO content_tags
 (content_id,content_type,associated_asset_type,associated_asset_id,context_id,context_type,tag_type,title,workflow_state,root_account_id,created_at,updated_at)
VALUES ({oid},'LearningOutcome','LearningOutcomeGroup',920003,{course},'Course','learning_outcome_association','Skills','active',{root},'2026-01-01','2026-01-01');
"""
fields = '''id _id __typename title description vendorGuid contextId contextType canEdit
  parentOutcomeGroup { _id title childGroupsCount }
  childGroupsCount outcomesCount matching:outcomesCount(searchQuery:"skills")
  absent:notImportedOutcomesCount(targetGroupId:"920002")
  childGroups(first:1) {
    __typename nodes { _id title outcomesCount }
    edges { __typename cursor node { _id } }
    pageInfo { startCursor endCursor hasNextPage hasPreviousPage }
  }'''
read = 'query Lookup($id:ID!) { group:learningOutcomeGroup(id:$id) {' + fields + '} }'
wide = '''mutation Edit {
    __typename saved:updateLearningOutcomeGroup(input:{id:920001,title:"Moved",parentOutcomeGroupId:"920002"}) {
      __typename item:learningOutcomeGroup { ''' + fields + ''' } errors { attribute message }
    }
}'''
links = """query Links($filter:String) {
    group:learningOutcomeGroup(id:"920000") {
        outcomes(filter:$filter,first:2) {
            __typename pageInfo { hasNextPage endCursor }
            edges { id _id __typename canUnlink createdAt updatedAt group { _id title }
                node { __typename ... on LearningOutcome { _id title } } }
            nodes { __typename ... on LearningOutcome { _id title description canEdit } }
        }
    }
}"""
relay = base64.b64encode(b'LearningOutcomeGroup-920001').decode()
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    def add(name,doc,variables):
        CASES.append((name+'-'+role,None,doc,variables,S.get(role),'w',pre))
    add('group-tree',read,{'id':920000})
    add('group-branch',read,{'id':920001})
    add('group-wide',wide,{})
    add('group-links',links,{})
    add('group-link-cursor',links.replace('canUnlink','cursor canUnlink'),{})
    add('group-aligned',links,{'filter':'WITH_ALIGNMENTS'})
    add('group-unaligned',links,{'filter':'NO_ALIGNMENTS'})
    for label,values in [
        ('rename',{'id':relay,'title':'New','description':'<p>Notes</p><script>bad()</script>','vendorGuid':'vendor'}),
        ('move',{'parentOutcomeGroupId':920002}),('same',{'parentOutcomeGroupId':920000}),
        ('cycle',{'title':'Changed first','parentOutcomeGroupId':920003}),
        ('self',{'parentOutcomeGroupId':920001}),
        ('foreign',{'title':'Kept','parentOutcomeGroupId':920005}),
        ('missing',{'id':929999}),('deleted',{'id':920004}),
        ('account',{'id':920005,'title':'Account skills'}),
        ('blank',{'title':' '}),('null',{'title':None}),('long',{'vendorGuid':'x'*256,'title':'x'*256})]:
        add('group-'+label,ui,{'input':{'id':920001,**values}})
