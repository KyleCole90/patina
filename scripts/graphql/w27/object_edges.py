# Extra states for objects.py. The write harness restores the fixture before
# setting each state, then compares every row after the request.
CASES = []
for role in ['admin_pid','teacher_pid','student_pid','outsider_pid','logged_out']:
    for label,query,sql in [
        ('hidden-folder','{ folder(id:%d) { hidden currentlyLocked locked filesCount canUpload } }' % S['folder'],
         "UPDATE folders SET workflow_state='hidden' WHERE id=%d" % S['folder']),
        ('scheduled-folder','{ folder(id:%d) { hidden currentlyLocked locked unlockAt canUpload } }' % S['folder'],
         "UPDATE folders SET unlock_at='2028-03-10' WHERE id=%d" % S['folder']),
        ('rules','{ assignmentGroup(id:%d) { name rules { dropHighest dropLowest } } }' % S['extra']['AssignmentGroup'],
         "UPDATE assignment_groups SET rules=E'drop_highest:2\\ndrop_lowest:1' WHERE id=%d" % S['extra']['AssignmentGroup']),
        ('inactive','{ institutionalTag(id:%d) { name associationsCount category { associationsCount } } }' % S['extra']['InstitutionalTag'],
         "UPDATE institutional_tag_associations SET workflow_state='deleted' WHERE id=%d" % S['extra']['InstitutionalTagAssociation']),
    ]:
        CASES.append((label+'-'+role,None,query,{},S.get(role),'w',sql))
