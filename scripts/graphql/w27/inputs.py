# After w27/more.rb and --snap, run with w22/probe.py.
CASES = []
for role in ['teacher_pid', 'student_pid', 'outsider_pid', 'logged_out']:
    for label, doc, variables in [
        ('add', 'mutation Add { add: createUserInboxLabel(input:{names:["Blue", "Red"]}) { inboxLabels __typename } }', {}),
        ('remove', 'mutation Remove { deleteUserInboxLabel(input:{names:["Blue"]}) { errors { message } inboxLabels } }', {}),
        ('renamed', 'mutation Change($labels:[String!]!) { result:createUserInboxLabel(input:{names:$labels}) { inboxLabels } }', {'labels':['Science', 'Lab']}),
        ('typed', 'mutation Change($payload: CreateUserInboxLabelInput!) { result:createUserInboxLabel(input:$payload) { inboxLabels } }', {'payload':{'names':['Science', 'Lab']}}),
        ('typed-bad', 'mutation Change($payload: CreateUserInboxLabelInput!) { result:createUserInboxLabel(input:$payload) { inboxLabels } }', {'payload':{'names':[False]}}),
        ('list', 'query Progress { courses(ids: [%s]) { _id name courseCode } }' % S['course'], {}),
        ('mixed-lists', 'query Progress($user:ID!) { user(id:$user){name} courses(ids:[%s]) { name } }' % S['course'], {'user': S['teacher_id']}),
    ]:
        CASES.append((label+'-'+role, None, doc, variables, S.get(role), 'w'))
