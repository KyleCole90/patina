# MasteryScale and MasteryCalculation in ui/shared/outcomes/graphql.
import base64
from pathlib import Path

CASES = []
compare_reports = True
def ui(file, op):
    text=Path('ui/shared/outcomes/graphql/'+file+'.js').read_text()
    return "query "+op+"("+text.split("query "+op+"(",1)[1].split(chr(96),1)[0]
def seed(kind, context):
    return f"""INSERT INTO outcome_calculation_methods
        (id,context_type,context_id,calculation_int,calculation_method,workflow_state,root_account_id,created_at,updated_at)
        VALUES (910001,'{kind}',{context},65,'decaying_average','active',{S['root']},'2026-01-01','2026-01-01');
        INSERT INTO outcome_proficiencies
        (id,context_type,context_id,workflow_state,root_account_id,created_at,updated_at)
        VALUES (910002,'{kind}',{context},'active',{S['root']},'2026-01-01','2026-01-01');
        INSERT INTO outcome_proficiency_ratings
        (id,outcome_proficiency_id,description,points,mastery,color,created_at,updated_at,root_account_id,workflow_state)
        VALUES (910003,910002,'Developing',1,false,'FFAAAA','2026-01-01','2026-01-01',{S['root']},'active'),
               (910004,910002,'Strong',4,false,'00DD00','2026-01-01','2026-01-01',{S['root']},'active'),
               (910005,910002,'Meets',3,true,'AA00FF','2026-01-01','2026-01-01',{S['root']},'active');"""
method = '''id _id __typename calculationMethod calculationInt contextId contextType locked'''
scale = '''id _id __typename contextId contextType masteryPoints locked
  proficiencyRatingsConnection(first:2) {
    __typename nodes { _id points mastery description color __typename }
    edges { cursor __typename node { key:_id label:description } }
    pageInfo { startCursor endCursor hasPreviousPage hasNextPage __typename }
  }
  remainder:proficiencyRatingsConnection(after:"Mg",last:1){ nodes { description } }'''
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    for kind,context in [('Account',S['root']),('Course',S['course'])]:
        sql=seed(kind,context)
        for file,suffix in [('MasteryScale','Proficiency'),('MasteryCalculation','Calculation')]:
            op='Get'+kind+'Outcome'+suffix
            for label,pre in [('explicit',sql),('default','')]:
                CASES.append((op+'-'+label+'-'+role,None,ui(file,op),{'contextId':context},S.get(role),'w',pre))
        for node,pk,fields in [('OutcomeCalculationMethod',910001,method),('OutcomeProficiency',910002,scale)]:
            raw=node[0].lower()+node[1:]
            relay=base64.b64encode(f'{node}-{pk}'.encode()).decode()
            query='query Direct($id:ID!) { direct:'+raw+'(id:$id){'+fields+'} node(id:$id){ ... on '+node+' {'+fields+'} } }'
            CASES.append((node+'-'+kind+'-'+role,None,query,{'id':relay},S.get(role),'w',sql))
    CASES.append(('inherit-'+role,None,'query Inherited { course(id:%d) { name outcomeCalculationMethod {%s} outcomeProficiency {%s} } }'%(S['course'],method,scale),
        {},S.get(role),'w',seed('Account',S['root'])))
