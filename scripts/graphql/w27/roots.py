# Run with graphql/w22/probe.py after graphql/exec/setup.rb.
import base64
CASES = []
for label, query, variables in [
    ("user", "query Profile($id: ID!) { person: user(id: $id) { id _id name shortName pronouns __typename } }", {"id": S["student_id"]}),
    ("course", '{ course(id: "%s") { id _id state courseCode name assetString __typename } }' % S["course"], {}),
    ("account", '{ account(id: "%s") { id _id name workflowState } }' % S["root"], {}),
    ("mixed", 'query Mixed($c: ID!, $u: ID!) { course(id: $c) { name courseCode } user(id: $u) { name } }', {"c": S["course"], "u": S["teacher_id"]}),
    ("legacy", '{ legacyNode(type: User, _id: %s) { id __typename ... on User { name pronouns } } }' % S["student_id"], {}),
    ("relay", 'query Resolve($key: ID!) { node(id: $key) { id __typename ... on Course { name } ... on User { shortName } } }', {"key": base64.b64encode(("User-" + str(S["student_id"])).encode()).decode()}),
    ("no-row", '{ user(id: "999999999") { name } }', {}),
    ("bad-id", '{ user(id: "a") { name } }', {}),
]:
    for user in ["teacher_pid", "student_pid", "outsider_pid", "logged_out"]:
        CASES.append((label + "-" + user, None, query, variables, S.get(user), "w"))
