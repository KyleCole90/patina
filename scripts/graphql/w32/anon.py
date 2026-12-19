"""w32 graphql-tail-2: what an anonymous user sees at each GraphQL root.

Anonymous ad hoc documents with the persisted-query flag on (outside the
app, so the request's own text runs with no user), against a private
course, a public one (`is_public`) and one public to signed-in users
(`is_public_to_auth_users`). Seed: w30 seed plus w31/seed_b.rb.
"""
import base64
exec(open(__file__.replace("w32/anon.py", "w31/b_common.py")).read())
CASES = []
C, A1, A3 = S["course"], S["assignment"], S["assignment3"]
FLAG = ("INSERT INTO feature_flags (context_type, context_id, feature, state, created_at, updated_at) "
        "VALUES ('Account', 1, 'graphql_persisted_queries', 'on', now(), now());")
VIS = {
    "private": "",
    "public": f"UPDATE courses SET is_public = true WHERE id = {C};",
    "auth": f"UPDATE courses SET settings = E'---\\n:is_public_to_auth_users: true\\n' WHERE id = {C};",
}
rid = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
DOCS_ = [
    ("course", f'{{ course(id: "{C}") {{ _id id name courseCode state assetString __typename }} }}'),
    ("course-sis", '{ course(sisId: "nope") { _id } }'),
    ("course-legacy", f'{{ legacyNode(_id: "{C}", type: Course) {{ ... on Course {{ _id name }} }} }}'),
    ("course-node", f'{{ node(id: "{rid("Course", C)}") {{ __typename ... on Course {{ _id }} }} }}'),
    ("course-deep", f'{{ course(id: "{C}") {{ _id assignmentsConnection {{ nodes {{ _id }} }} }} }}'),
    ("course-missing", '{ course(id: "999999") { _id } }'),
    ("course-meta", f'{{ __typename course(id: "{C}") {{ _id }} }}'),
    ("course-twice", f'{{ a: course(id: "{C}") {{ _id }} b: course(id: "{C}") {{ name }} }}'),
    ("assignment", f'{{ assignment(id: "{A1}") {{ _id }} }}'),
    ("assignment-unpub", f'{{ assignment(id: "{A3}") {{ _id }} }}'),
    ("assignment-group", f'{{ assignmentGroup(id: "{S["assignment_group"]}") {{ _id }} }}'),
    ("account", '{ account(id: "1") { _id name } }'),
    ("user", f'{{ user(id: "{S["teacher_id"]}") {{ _id name }} }}'),
    ("term", '{ term(id: "1") { _id } }'),
    ("section", f'{{ legacyNode(_id: "{S["section"]}", type: Section) {{ ... on Section {{ _id }} }} }}'),
    ("group", f'{{ legacyNode(_id: "{S["group"]}", type: Group) {{ ... on Group {{ _id }} }} }}'),
    ("setting", '{ internalSetting(name: "nope") { _id } }'),
    ("settings", '{ internalSettings { _id } }'),
    ("inbox", '{ myInboxSettings { _id } }'),
    ("all-courses", '{ allCourses { _id } }'),
    ("notifications", '{ accountNotifications { _id } }'),
    ("invitations", '{ enrollmentInvitations { _id } }'),
]
pq = "GetModulesStudentQuery"
for vis, pre in VIS.items():
    for label, text in DOCS_:
        CASES.append((f"anon-{vis}-{label}", {"operationName": pq, "query": text, "variables": {"courseId": str(C)}},
                      {}, None, "w", FLAG + pre))
# signed-in viewers of the same course states keep their answers
for vis, pre in VIS.items():
    for who, pid in [("outsider", S["outsider_pid"]), ("student", S["student_pid"])]:
        CASES.append((f"{who}-{vis}-course", f'{{ course(id: "{C}") {{ _id name }} }}', {}, pid, "w", pre))
        CASES.append((f"{who}-{vis}-assignment", f'{{ assignment(id: "{A1}") {{ _id }} }}', {}, pid, "w", pre))
