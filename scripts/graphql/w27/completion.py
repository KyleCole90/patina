"""SetModuleItemCompletion on the assignment page, with and without planner sync."""
from base64 import b64encode
from pathlib import Path

CASES = []
compare_reports = True
source = Path('ui/shared/assignments/graphql/student')
ui = (source/'Mutations.js').read_text().split('export const SET_MODULE_ITEM_COMPLETION = gql`')[1].split('${Error.fragment}')[0]
ui += (source/'Error.js').read_text().split('fragment: gql`')[1].split('`')[0]
query = '''mutation Complete($input:SetModuleItemCompletionInput!) {
  result:setModuleItemCompletion(input:$input) {
    __typename errors {attribute message}
    item:moduleItem {id _id __typename title url published module { _id name }}
  }
}'''
mid, tag, uid, root = S['module'], S['extra']['ModuleItem'], S['student_id'], S['root']
requirement = f"""UPDATE context_modules SET completion_requirements='---
- :id: {tag}
  :type: must_mark_done
' WHERE id={mid};"""
met = requirement + f"""INSERT INTO context_module_progressions
(context_module_id,user_id,workflow_state,created_at,updated_at,lock_version,root_account_id,requirements_met,current)
VALUES ({mid},{uid},'completed','2026-01-01','2026-01-01',0,{root},'---
- :id: {tag}
  :type: must_mark_done
',true);"""

def relay(kind, key):
    return b64encode(f'{kind}-{key}'.encode()).decode()

for role in ('student_pid','teacher_pid','admin_pid','outsider_pid','logged_out'):
    for label, doc, module, item, done, pre in [
        ('ui',ui,mid,tag,True,requirement), ('undo',ui,mid,tag,False,met),
        ('read',query,mid,tag,True,requirement), ('again',query,mid,tag,True,met),
        ('simple',query,mid,tag,True,''), ('missing-progress',query,mid,tag,False,requirement),
        ('undo-empty',query,mid,tag,False,met.replace('completed','unlocked').replace('must_mark_done','must_view')),
        ('relay',query,relay('ContextModule',mid),relay('ContextModuleItem',tag),True,requirement),
        ('wrong',query,relay('Module',mid),relay('ModuleItem',tag),True,requirement),
        ('invalid',query,mid,'!',True,''), ('absent',query,mid,930101,True,''),
        ('deleted',query,mid,tag,True,f"UPDATE context_modules SET workflow_state='deleted' WHERE id={mid}"),
        ('unpublished',query,mid,tag,True,f"UPDATE context_modules SET workflow_state='unpublished' WHERE id={mid}"),
        ('deleted-tag',query,mid,tag,True,f"UPDATE content_tags SET workflow_state='deleted' WHERE id={tag}"),
    ]:
        args = dict(moduleId=module,itemId=item,done=done)
        CASES.append(('completion-'+label+'-'+role,None,doc,args if doc==ui else dict(input=args),S.get(role),'w',pre))
