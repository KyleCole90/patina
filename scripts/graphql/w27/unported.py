"""A document outside the ported fields: Rust answers 500 + ErrorReport."""
CASES = []
compare_reports = True
cid = S['course']
doc = '''query U($id: ID!) { course(id: $id) { assignmentGroupsConnection {
  nodes { rules { dropLowest dropHighest } } } } }'''
for role in ('teacher_pid', 'student_pid'):
    CASES.append(('unported-' + role, None, doc, dict(id=str(cid)), S.get(role), 'w', ''))
