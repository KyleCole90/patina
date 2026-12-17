"""The grade status mutation uses a plural GraphQL input type."""
CASES=[]
compare_reports=True
sid,teacher,root=S['submission'],S['teacher_id'],S['root']
doc='''mutation Grade($input:UpdateSubmissionsGradeStatusInput!){
  change:updateSubmissionGradeStatus(input:$input) {
    __typename submission { __typename _id id userId assignmentId gradingStatus latePolicyStatus
      customGradeStatus customGradeStatusId excused grade score } errors { attribute message }
  }
}'''
pre=f"""INSERT INTO custom_grade_statuses(id,root_account_id,created_by_id,name,color,icon,workflow_state,
applies_to_submissions,applies_to_final_grade,allow_final_grade_value,created_at,updated_at)
VALUES(930082,{root},{teacher},'Needs help','#333333',NULL,'active',true,true,true,'2026-01-01','2026-01-01');"""
for role in ['teacher_pid','student_pid','admin_pid','outsider_pid','logged_out']:
    for label,values,change in [
        ('late',{'latePolicyStatus':'late'},''),
        ('extended',{'latePolicyStatus':'extended'},''),
        ('missing',{'latePolicyStatus':'missing'},''),
        ('custom',{'customGradeStatusId':930082},''),
        ('both',{'customGradeStatusId':930082,'latePolicyStatus':'excused'},'excused=true'),
        ('excuse',{'latePolicyStatus':'excused'},''),
        ('invalid',{'latePolicyStatus':'wrong'},''),
        ('bad-custom',{'customGradeStatusId':939999},''),
        ('none',{'latePolicyStatus':'none'},'excused=true'),
        ('clear',{'latePolicyStatus':None,'customGradeStatusId':None},'custom_grade_status_id=930082'),
        ('omitted',{},'excused=true'),
        ('noop',{'latePolicyStatus':'late'},'late_policy_status=\'late\''),
        ('unknown',{'submissionId':939999},''),('bad',{'submissionId':'!'},''),
        ('checkpoint',{'checkpointTag':'reply_to_topic','latePolicyStatus':'late'},'')]:
        sql=pre+(f"UPDATE submissions SET {change} WHERE id={sid};" if change else '')
        CASES.append(('status-'+label+'-'+role,None,doc,{'input':{'submissionId':sid,**values}},S.get(role),'w',sql))

# The scoped uniqueness validation affects attribute order in assignment versions.
for role in ["teacher_pid", "admin_pid"]:
    for label, sis in [("nil", "NULL"), ("blank", "''")]:
        sql = f"UPDATE assignments SET sis_source_id={sis} WHERE id={S['assignment']}"
        CASES.append((f"status-excuse-{label}-{role}", None, doc,
                      {"input": {"submissionId": sid, "latePolicyStatus": "excused"}}, S[role], "w", sql))
