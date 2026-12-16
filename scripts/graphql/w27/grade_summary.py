# Existing users of the shared Grade Summary rendering and save callbacks.
from pathlib import Path
CASES = []
compare_reports = True
grade_list = Path('rust/crates/web-graphql/src/routes/graphql/ops_reads/get_assignments.graphql').read_text()
for role in ['teacher_pid','student_pid','outsider_pid','logged_out']:
    CASES.append(('read-'+role,None,grade_list,
        {'courseID':S['course'],'studentId':S['student_id']},S.get(role),'w'))
    CASES.append(('set-grade-'+role,'ops_w12_writes.rs','DOC_UPDATE_SUBMISSION_SCORE',
        {'submissionId':S['submission'],'score':12},S.get(role),'w'))
