# Full HTTP + public schema comparisons using w22/probe.py and the w27 seed.
CASES = []
for user in ['teacher_pid','student_pid','outsider_pid','logged_out']:
    for label, query, variables, operation in [
        ('nested', '''query Mix($course: ID!, $module: ID!, $viewer: ID!) {
          __typename
          me: user(id: $viewer) { name }
          first: course(id: $course) { name }
          stats: course(id: $course) { outcomeAlignmentStats { totalOutcomes alignedOutcomes } }
          metadata: __type(name: "Course") { name kind }
          items: legacyNode(type: Module, _id: $module) {
            ... on Module { moduleItemsConnection(first: 1000) { edges { node { title } } } }
          }
        }''', {'course':S['course'],'module':S['module'],'viewer':S['teacher_id']},'Mix'),
        ('repeat','''query Repeated($one: ID!, $two: ID!) {
          a: legacyNode(type: User, _id: $one) { ... on User { id inboxLabels } }
          b: legacyNode(type: User, _id: $two) { ... on User { id inboxLabels } }
        }''', {'one':S['student_id'],'two':S['teacher_id']},'Repeated'),
        ('metadata','{ __schema { queryType { name } } course(id: %s) { name } }' % S['course'],{},None),
        ('multi','query A { __typename } query B($id: ID!) { course(id:$id) { name } }',{},'B'),
        ('single','query A { __typename }',{},'B'),
        ('anon','{ __typename }',{},'B'),
        ('skip','query Skip($skip: Boolean!) { __typename @skip(if:$skip) }',{'skip':True},'Skip'),
    ]:
        CASES.append((label+'-'+user,None,query,variables,S.get(user),'w','',operation))
