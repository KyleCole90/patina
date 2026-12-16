# MasteryCalculation.js plus schema mutations that use the same model.
from pathlib import Path
import base64

CASES = []
compare_reports = True
create = Path('ui/shared/outcomes/graphql/MasteryCalculation.js').read_text().split('export const SET_OUTCOME_CALCULATION_METHOD = gql`',1)[1].split('`',1)[0]
update = '''mutation Change($input: UpdateOutcomeCalculationMethodInput!) {
  save:updateOutcomeCalculationMethod(input:$input) {
    __typename outcomeCalculationMethod { id _id calculationInt calculationMethod contextId contextType locked }
    errors { __typename attribute message }
  }
}'''
delete = '''mutation Remove($id:ID!) {
  deleteOutcomeCalculationMethod(input:{id:$id}) {
    __typename outcomeCalculationMethodId errors { message attribute }
  }
}'''
key = 910001
relay = base64.b64encode(f'OutcomeCalculationMethod-{key}'.encode()).decode()
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    for kind,context in [('Account',S['root']),('Course',S['course'])]:
        pre=f"""INSERT INTO outcome_calculation_methods
            (id,context_type,context_id,calculation_int,calculation_method,workflow_state,root_account_id,created_at,updated_at)
            VALUES ({key},'{kind}',{context},65,'decaying_average','active',{S['root']},'2026-01-01','2026-01-01');"""
        data={'contextId':context,'contextType':kind,'calculationMethod':'highest','calculationInt':None}
        suffix=kind+'-'+role
        for label,sql in [('create',''),('upsert',pre),('revive',pre.replace("'active'","'deleted'"))]:
            CASES.append((label+'-'+suffix,None,create,data,S.get(role),'w',sql))
        for label,fields in [('update',{'id':relay,'calculationInt':71}),('same',{'id':key,'calculationInt':65}),
                             ('invalid',{'id':key,'calculationMethod':'unknown'}),('range',{'id':key,'calculationInt':100})]:
            CASES.append((label+'-'+suffix,None,update,{'input':fields},S.get(role),'w',pre))
        CASES.append(('delete-'+suffix,None,delete,{'id':relay},S.get(role),'w',pre))
    for label,data in [('bad-context',{'contextType':'Group','contextId':1}),('missing-context',{'contextType':'Course','contextId':987654321})]:
        CASES.append((label+'-'+role,None,create,dict(data,calculationMethod='average'),S.get(role),'w'))
    for label,raw in [('invalid-id','!'),('wrong-id','VXNlci0x'),('missing-id',key)]:
        CASES.append((label+'-'+role,None,delete,{'id':raw},S.get(role),'w'))
