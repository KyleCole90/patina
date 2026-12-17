"""Course and account group sets and groups, including callback-created members."""
from base64 import b64encode
CASES=[]
compare_reports=True
group_uuids=True
cid,root,cat = S['course'],S['root'],S['extra']['GroupSet']
group = '__typename _id id name assetString nonCollaborative membersCount state createdAt updatedAt'
category = '__typename _id id name memberLimit selfSignup autoLeader nonCollaborative sisId'
new_set = '''mutation CreateGroupSet($input:CreateGroupSetInput!){
  create:createGroupSet(input:$input) {
    __typename errors {attribute message}
    groupSet { %s singleTag groups { %s } }
  }
}''' % (category,group)
new_group = '''mutation CreateGroupInSet($input:CreateGroupInSetInput!){
  create:createGroupInSet(input:$input) {
    __typename errors {attribute message} group { %s groupCategory { %s } }
  }
}''' % (group,category)
tag_on = f"""UPDATE accounts SET settings='---
:allow_assign_to_differentiation_tags:
  :value: true
  :locked: false
' WHERE id={root};"""
tag_cat = f'UPDATE group_categories SET non_collaborative=true WHERE id={cat};'
for role in ('teacher_pid','student_pid','admin_pid','outsider_pid','logged_out'):
    for label,changes in [
        ('course',{}),('account',dict(contextId=root,contextType='account')),
        ('missing',dict(contextId=950000)), ('bad',dict(contextId='!')),
        ('limit',dict(groupLimit=3)),('invalid-limit',dict(groupLimit=1)),
        ('signup',dict(enableSelfSignup=True,restrictSelfSignup=True,groupLimit=5)),
        ('auto',dict(enableAutoLeader=True,autoLeaderType='first')),
        ('auto-missing',dict(enableAutoLeader=True)),
        ('async',dict(createGroupCount=2,assignAsync=True)),
        ('count',dict(createGroupCount=1,assignUnassignedMembers=True)),
        ('section',dict(createGroupCount=1,groupBySection=True)),
        ('member',dict(createGroupMemberCount=3)),('tag',dict(nonCollaborative=True)),
        ('reserved',dict(name='Student Groups')), ('taken',dict(name='Project teams')),
        ('blank',dict(name='  ')), ('long',dict(name='x'*256))]:
        args=dict(contextId=cid,contextType='course',name='Teams')
        args.update(changes)
        CASES.append(('set-'+label+'-'+role,None,new_set,dict(input=args),S.get(role),'w',''))
    for label,changes,sql in [
        ('basic',{},''),('limit',{},f'UPDATE group_categories SET group_limit=3 WHERE id={cat}'),
        ('blank',dict(name=' '),''),('long',dict(name='x'*256),''),
        ('missing',dict(groupSetId=960000),''),('bad',dict(groupSetId='!'),''),
        ('relay',dict(groupSetId=b64encode(f'GroupSet-{cat}'.encode()).decode()),''),
        ('tag-disabled',dict(nonCollaborative=True),tag_cat),('tag',dict(nonCollaborative=True),tag_on+tag_cat),
        ('tag-wrong',{},tag_cat),('deleted',{},f"UPDATE group_categories SET deleted_at='2026-03-01' WHERE id={cat}"),
        ('topics',{},f"UPDATE discussion_topics SET group_category_id={cat} WHERE id={S['topic']}")]:
        args=dict(groupSetId=cat,name='Yellow')
        args.update(changes)
        CASES.append(('group-'+label+'-'+role,None,new_group,dict(input=args),S.get(role),'w',sql))
