"""w32 graphql-tail-2: more ad hoc paging and users documents.

Edges forms read from a known `nodes`, `first: $n` under renamed root
variables, and `User.enrollments` without `courseId` for several viewers.
Seed: w30 seed plus w31/seed_b.rb.
"""
exec(open(__file__.replace("w32/adhoc2.py", "w31/b_common.py")).read())
CASES = []
C = str(S["course"])
q = lambda label, text, v=None, pid=T: CASES.append((label, text, v or {}, pid))
q("edges-var", 'query X($id: ID!, $n: Int) { course(id: $id) { assignmentsConnection(first: $n) { edges { node { _id name } } } } }', {"id": C, "n": 3})
q("edges-alias", 'query X($id: ID!) { course(id: $id) { assignmentsConnection(first: 2) { e: edges { n: node { _id } m: node { name } } } } }', {"id": C})
q("edges-and-nodes", 'query X($id: ID!) { course(id: $id) { assignmentsConnection(first: 2) { nodes { _id } edges { node { _id } } } } }', {"id": C})
q("var-null", 'query X($id: ID!, $n: Int) { course(id: $id) { assignmentsConnection(first: $n) { nodes { _id } } } }', {"id": C, "n": None})
q("var-absent", 'query X($id: ID!, $n: Int) { course(id: $id) { assignmentsConnection(first: $n) { nodes { _id } } } }', {"id": C})
q("var-literal-id", 'query X($n: Int) { course(id: "%s") { assignmentsConnection(first: $n) { nodes { _id } } } }' % C, {"n": 1})
q("users-edges", 'query X($id: ID!) { course(id: $id) { usersConnection(first: 3) { edges { node { _id enrollments { _id } } } } } }', {"id": C})
q("users-literal", '{ course(id: "%s") { usersConnection { nodes { name } } } }' % C)
q("users-relay", 'query X($id: ID!) { course(id: $id) { usersConnection { nodes { _id } } } }', {"id": "Q291cnNlLTE="})
q("users-missing", 'query X($id: ID!) { course(id: $id) { usersConnection { nodes { _id } } } }', {"id": "999999"})
for role, pid in ROLES:
    q(f"users-enrollments-{role}", 'query X($id: ID!) { course(id: $id) { usersConnection { nodes { _id id name enrollments { _id } } } } }', {"id": C}, pid)
