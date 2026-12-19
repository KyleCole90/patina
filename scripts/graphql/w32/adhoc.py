"""w32 graphql-tail: valid ad hoc documents no UI document spells out.

Root id/sisId argument errors, page sizes on projected connections, and
anonymous ad hoc queries with the persisted-query flag on. Seed: w30 seed
plus w31/seed_b.rb (the audit-b seed).
"""
exec(open(__file__.replace("w32/adhoc.py", "w31/b_common.py")).read())
CASES = []
C = str(S["course"])
q = lambda label, text, v=None, pid=T: CASES.append((label, text, v or {}, pid))
# QueryType: exactly one of id and sisId
q("missing-arg-course", "{ course { _id } }")
q("missing-arg-account", "{ account { _id name } }")
q("missing-arg-term", "{ term { _id } }")
q("missing-arg-group", "{ assignmentGroup { _id } }")
q("missing-arg-assignment", "{ assignment { _id } }")
q("both-args-course", f'{{ course(id: "{C}", sisId: "x") {{ _id }} }}')
q("null-literal-course", "{ course(id: null) { _id name } }")
q("null-var-course", "query X($id: ID) { course(id: $id) { _id } }", {"id": None})
q("absent-var-course", "query X($id: ID) { course(id: $id) { _id } }")
q("null-var-twice", "query X($id: ID) { a: course(id: $id) { _id } b: account(id: $id) { _id } }")
q("missing-arg-student", "{ course { _id } }", pid=ST)
q("missing-arg-bad-field", "{ course { _id nope } }")
q("missing-arg-with-meta", "{ course { _id } __typename }")
# page sizes on a connection a known document selects without arguments
for n in ["1000", "-1", "0", "1", "2", "3", "5", "100", "101"]:
    q(f"page-assignments-{n}", f'query X($id: ID!) {{ course(id: $id) {{ assignmentsConnection(first: {n}) {{ nodes {{ _id }} }} }} }}', {"id": C})
q("page-assignments-var", 'query X($id: ID!, $n: Int) { course(id: $id) { assignmentsConnection(first: $n) { nodes { _id name } } } }', {"id": C, "n": 2})
q("page-assignments-edges", 'query X($id: ID!) { course(id: $id) { assignmentsConnection(first: 2) { edges { node { _id } } } } }', {"id": C})
q("page-users-big", 'query X($id: ID!) { course(id: $id) { usersConnection(first: 100000) { nodes { _id enrollments { _id } } } } }', {"id": C})
q("page-users-2", 'query X($id: ID!) { course(id: $id) { usersConnection(first: 2) { nodes { _id name } } } }', {"id": C})
q("page-student", 'query X($id: ID!) { course(id: $id) { assignmentsConnection(first: 1000) { nodes { _id } } } }', {"id": C}, ST)
q("page-outsider", 'query X($id: ID!) { course(id: $id) { assignmentsConnection(first: 1000) { nodes { _id } } } }', {"id": C}, S["outsider_pid"])
# anonymous ad hoc documents with the persisted-query flag on
pq = "GetModulesStudentQuery"
FLAG = "INSERT INTO feature_flags (context_type, context_id, feature, state, created_at, updated_at) VALUES ('Account', 1, 'graphql_persisted_queries', 'on', now(), now());"
for label, text in [("typename", "{ __typename }"), ("schema", "{ __schema { queryType { name } } }"),
                    ("invalid", "{ nope }"), ("unparsable", "{ course("),
                    ("type", '{ __type(name: "Course") { name kind } }'),
                    ("course", f'{{ course(id: "{C}") {{ _id }} }}')]:
    CASES.append((f"anon-flag-on-{label}", {"operationName": pq, "query": text, "variables": {"courseId": C}}, {}, None, "w", FLAG))
CASES.append(("anon-flag-off-typename", {"operationName": pq, "query": "{ __typename }", "variables": {"courseId": C}}, {}, None))
# FieldsWillMerge: one response key, different fields or arguments
for label, text in [
        ("alias-names", f'{{ course(id: "{C}") {{ x: name x: _id }} }}'),
        ("alias-args", f'{{ a: course(id: "{C}") {{ _id }} a: course(id: "999") {{ _id }} }}'),
        ("nested", f'{{ a: course(id: "{C}") {{ x: name }} a: course(id: "{C}") {{ x: courseCode }} }}'),
        ("frag", f'query Q {{ course(id: "{C}") {{ ...F x: name }} }} fragment F on Course {{ x: _id }}'),
        ("exclusive", f'{{ legacyNode(_id: "{C}", type: Course) {{ ... on Course {{ x: name }} ... on User {{ x: _id }} }} }}'),
        ("same", f'{{ course(id: "{C}") {{ name name }} }}'),
        ("many", f'{{ course(id: "{C}") {{ x: name x: name x: _id x: courseCode x: name x: _id }} }}'),
        ("obj-args", f'{{ course(id: "{C}") {{ a: assignmentsConnection(filter: {{gradingPeriodId: "1"}}) {{ nodes {{ _id }} }} a: assignmentsConnection(filter: {{gradingPeriodId: null}}) {{ nodes {{ _id }} }} }} }}'),
        ("typename", f'{{ course(id: "{C}") {{ x: __typename x: name }} }}'),
        ("plus-other-error", f'{{ course(id: "{C}") {{ x: name x: _id nope }} }}')]:
    q(f"merge-{label}", text)
q("merge-var-args", "query Q($a: ID!, $b: ID!) { c: course(id: $a) { _id } c: course(id: $b) { _id } }", {"a": C, "b": "999"})
q("merge-anon-flag-off", f'{{ course(id: "{C}") {{ x: name x: _id }} }}', pid=None)
