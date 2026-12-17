"""MutationAuditLog.tsx with DynamoDB absent, or configured against audit_ddb.py."""
from pathlib import Path
import base64

CASES = []
compare_reports = True
ui = Path('ui/features/account_admin_tools/react/MutationAuditLog.tsx').read_text().split('const MUTATION_LOG_QUERY = gql`')[1].split('`')[0]
wide = '''query Find($asset: String!, $after: String) {
  logs:auditLogs {
    __typename events:mutationLogs(assetString:$asset,after:$after) {
      __typename
      pageInfo { startCursor endCursor hasNextPage hasPreviousPage }
      edges { cursor __typename node { __typename mutationId assetString mutationName timestamp params
        user { __typename _id name id } realUser { _id name } } }
    }
  }
}'''
cursor=base64.urlsafe_b64encode(b'1770000000-abc-0').decode().rstrip('=')
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    def add(label,doc,values,pre=''):
        CASES.append((label+'-'+role,None,doc,values,S.get(role),'w',pre))
    data={'first':2,'assetString':'course_'+str(S['course'])}
    add('audit-ui',ui,data)
    add('audit-dates',ui,dict(data,after=cursor,startDate='2025-12-31T23:59:59Z',endDate='2026-05-05T00:00:00Z'))
    add('audit-empty',ui,dict(data,assetString='empty'))
    add('audit-internal',wide,{'asset':'course_'+str(S['course'])})
    add('audit-edges',wide,{'asset':'other','after':cursor})
    add('audit-bad-cursor',wide,{'asset':'other','after':'!'})
    add('audit-typename','query { auditLogs { __typename } }',{})
    add('audit-failure',ui,dict(data,assetString='failure'))
    add('audit-mixed','query { __typename auditLogs { __typename } user(id:"%s") { _id } }'%S['student_id'],{})
