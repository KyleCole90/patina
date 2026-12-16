# UI operations from account_settings/react/internal_settings and jobs_v2.
# Run after settings.rb and probe.py --snap.
import base64
CASES = []
compare_reports = True
public = S['extra']['InternalSetting']
relay = base64.b64encode(f'InternalSetting-{public}'.encode()).decode()
for role in ['admin_pid', 'teacher_pid', 'outsider_pid', 'logged_out']:
    def add(label, doc, **variables):
        CASES.append((label+'-'+role, None, doc, variables, S.get(role), 'w'))
    add('list', 'query GetInternalSettings { internalSettings { id name value secret } }')
    add('by-name', 'query GetSetting($name: String!) { internalSetting(name: $name) { id value } }', name='graphql.test')
    add('read', '''query Settings($id: ID!) {
      first: internalSetting(id: $id) { id _id name secret value createdAt updatedAt __typename }
      second: internalSetting(name: "graphql.private") { id secret value }
      third: node(id: $id) { ... on InternalSetting { name value } }
      missing: internalSetting(name: "graphql.missing") { name }
    }''', id=relay)
    add('missing-key', '{ internalSetting { name } }')
    add('both-keys', '{ internalSetting(name: "graphql.test", id: 1) { id } }')
    create = '''mutation CreateInternalSetting($name: String!, $value: String!) {
      createInternalSetting(input: {name: $name, value: $value}) {
        internalSetting { id value secret } errors { message }
      }
    }'''
    add('create', create, name='graphql.new', value='new')
    add('replace', create, name='graphql.test', value='replace')
    add('replace-hidden', create, name='graphql.private', value='hidden')
    update = '''mutation UpdateInternalSetting($internalSettingId: ID!, $value: String!) {
      updateInternalSetting(input: {internalSettingId: $internalSettingId, value: $value}) {
        internalSetting { id value secret } errors { message }
      }
    }'''
    delete = '''mutation DeleteInternalSetting($internalSettingId: ID!) {
      deleteInternalSetting(input: {internalSettingId: $internalSettingId}) {
        internalSettingId errors { message }
      }
    }'''
    for label, key in [('legacy',public), ('relay',relay), ('secret',S['secret']), ('missing','99999999'), ('wrong','VXNlci0x'), ('invalid','!')]:
        add('update-'+label, update, internalSettingId=key, value='modified')
        add('delete-'+label, delete, internalSettingId=key)
    add('typed', '''mutation Typed($input: UpdateInternalSettingInput!) {
       changed: updateInternalSetting(input: $input) {
         __typename internalSetting { _id name value } errors { message }
       }
    }''', input={'internalSettingId':relay, 'value':'typed'})
