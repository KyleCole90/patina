# Run with graphql/w22/probe.py after scopes.rb, then probe.py --snap.
CASES = []
for path in ["/api/graphql", "/api/graphql.json"]:
    for variables in [{"courseId": S["course"]}, {"courseId": None}]:
        CASES.append((path + str(variables), None,
                      "query GetCourseName($courseId: ID!) { legacyNode(_id: $courseId, type: Course) { ... on Course { _id name } } }",
                      variables, None, "w", "", None, path, S["scoped_token"]))
