# OutcomeProficiencyBase validation, replace_ratings and soft deletion.
import base64

CASES = []
compare_reports = True
select = '''{
  __typename outcomeProficiency {
    id _id contextId contextType locked masteryPoints
    proficiencyRatingsConnection {
      nodes { _id description color mastery points }
      pageInfo { hasNextPage endCursor }
    }
  }
  errors { __typename attribute message }
}'''
create='mutation Create($input: CreateOutcomeProficiencyInput!) { createOutcomeProficiency(input:$input) '+select+' }'
update='mutation Change($input: UpdateOutcomeProficiencyInput!) { change:updateOutcomeProficiency(input:$input) '+select+' }'
delete='mutation Delete($id: ID!) { deleteOutcomeProficiency(input:{id:$id}) { __typename outcomeProficiencyId errors{message} } }'
key=910002
relay=base64.b64encode(f'OutcomeProficiency-{key}'.encode()).decode()
good=[{'description':'Strong','mastery':False,'points':4.0,'color':'00DD00'},
      {'description':'Meets','mastery':True,'points':3.0,'color':'AA00FF'}]
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    for kind,context in [('Account',S['root']),('Course',S['course'])]:
        pre=f"""INSERT INTO outcome_proficiencies
        (id,context_type,context_id,workflow_state,root_account_id,created_at,updated_at)
        VALUES ({key},'{kind}',{context},'active',{S['root']},'2026-01-01','2026-01-01');
        INSERT INTO outcome_proficiency_ratings
        (id,outcome_proficiency_id,description,points,mastery,color,created_at,updated_at,root_account_id,workflow_state)
        VALUES (910004,{key},'Strong',4,false,'00DD00','2026-01-01','2026-01-01',{S['root']},'active'),
               (910005,{key},'Meets',3,true,'AA00FF','2026-01-01','2026-01-01',{S['root']},'active');"""
        suffix=kind+'-'+role
        change=[dict(good[0],points=4.25),good[1]]
        for label,ratings in [('new',good),('empty',[]),('mastery',good[:1]),('order',good[::-1]),
                              ('invalid',[dict(good[1],description='',points=-1,color='fake')])]:
            data={'contextType':kind,'contextId':context,'proficiencyRatings':ratings}
            CASES.append((label+'-'+suffix,None,create,{'input':data},S.get(role),'w'))
        for label,ratings in [('update',change),('same',good),('shrink',good[1:]),
                              ('grow',good+[dict(good[0],points=0)]),('null',None)]:
            CASES.append((label+'-'+suffix,None,update,{'input':{'id':relay,'proficiencyRatings':ratings}},S.get(role),'w',pre))
        CASES.append(('delete-'+suffix,None,delete,{'id':relay},S.get(role),'w',pre))
    CASES.append(('missing-'+role,None,delete,{'id':key},S.get(role),'w'))
