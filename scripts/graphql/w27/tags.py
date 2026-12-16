"""GraphQL management of institutional tags under the domain root account."""
import base64

CASES = []
compare_reports = True
category = S['extra']['InstitutionalTagCategory']
tag = S['extra']['InstitutionalTag']
student = S['student_id']
root = S['root']
fields = 'id _id __typename workflowState name description associationsCount'
relation = 'tag { '+fields+' category { '+fields+' } } user { _id id name __typename }'
flag = "UPDATE feature_flags SET state='off' WHERE feature='institutional_tags';"
assigned = f"""INSERT INTO institutional_tag_associations
   (institutional_tag_id,user_id,root_account_id,created_at,updated_at)
   VALUES ({tag},{student},{root},now(),now());"""
second = f"""INSERT INTO institutional_tag_categories
   (name,account_id,root_account_id,created_at,updated_at,id)
   VALUES ('New category',{root},{root},now(),now(),931111);"""
def relay(kind, key):
    return base64.b64encode(f'{kind}-{key}'.encode()).decode()
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    def add(label,verb,kind,data,sql=''):
        action = verb+'InstitutionalTag'
        if kind=='Category':
            action += 'Category'
        if 'archived' in data:
            action += 'ArchivedState'
        ty = action[0].upper()+action[1:]
        selection = {'Category':fields,'':fields+' category { '+fields+' }',
                     'Association':'id _id __typename '+relation}[kind]
        doc = f'''mutation {ty}($input:{ty}Input!) {{
          result:{action}(input:$input) {{
            __typename institutionalTag{kind} {{ {selection} }}
            errors {{ __typename attribute message }}
          }}
        }}'''
        CASES.append((label+'-'+role,None,doc,{'input':data},S.get(role),'w',sql))
    for kind,key,name,table in [('Category',category,'City','institutional_tag_categories'),
                                ('',tag,'City Center','institutional_tags')]:
        suffix = kind or 'Tag'
        base = {} if kind else {'categoryId':category,'description':'New location'}
        record = {'id':relay('InstitutionalTag'+kind,key)}
        add('new'+suffix,'create',kind,dict(base,name='North'))
        add('html'+suffix,'create',kind,dict(base,name='<b>North</b>',description='<script>bad</script><i>Note</i>'))
        add('blank'+suffix,'create',kind,dict(base,name=' ',description=''))
        add('duplicate'+suffix,'create',kind,dict(base,name=name.upper()))
        add('disabled'+suffix,'create',kind,dict(base,name='West'),flag)
        add('change'+suffix,'update',kind,dict(record,name='South',description='South end'),
            f'UPDATE {table} SET stuck_sis_fields=NULL WHERE id={key};')
        add('long'+suffix,'update',kind,dict(record,name='v'*256,description='d'*501))
        add('null'+suffix,'update',kind,dict(record,description=None))
        add('archive'+suffix,'update',kind,dict(record,archived=True),assigned)
        add('restore'+suffix,'update',kind,dict(record,archived=False),
            f"UPDATE {table} SET workflow_state='deleted' WHERE id={key};")
    add('move','update','',dict(id=tag,categoryId=931111),second)
    add('absent','update','',dict(id=tag,categoryId=931111))
    pair = dict(userId=student,tagId=tag)
    add('apply','apply','Association',pair)
    add('existing','apply','Association',pair,assigned)
    add('reapply','apply','Association',pair,assigned+"UPDATE institutional_tag_associations SET workflow_state='deleted' WHERE user_id IS NOT NULL;")
    add('remove','remove','Association',pair,assigned)
    add('removed','remove','Association',pair)
    add('wrong-user','apply','Association',dict(pair,userId=555550))
    add('missing-tag','remove','Association',dict(pair,tagId=555550))
    if role == 'admin_pid':
        add('tag-limit','create','',dict(name='Extra',categoryId=category,description='Over'),f"""
        INSERT INTO institutional_tags(name,description,category_id,root_account_id,created_at,updated_at)
        SELECT 'Tag '||n,'new',{category},{root},now(),now() FROM generate_series(1,49) n;""")
        add('category-limit','create','Category',dict(name='Extra'),f"""
        INSERT INTO institutional_tag_categories(name,account_id,root_account_id,created_at,updated_at)
        SELECT 'Category '||n,{root},{root},now(),now() FROM generate_series(1,49) n;""")
