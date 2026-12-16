# Run with graphql/w22/probe.py after graphql/exec/setup.rb.
CASES = []
for label, custom in [
    ("number", 2), ("mixed", {"course": 1}), ("null", {"role": None}),
    ("list", ["bad"]), ("strings", {"course": "A"}), ("empty", {}),
]:
    for user in ["teacher_pid", "outsider_pid", "logged_out"]:
        # Omit contextId to observe validation without creating a discussion.
        variables = {"input": {"contextType": "Course", "assignment": {"assetProcessors": [
            {"newContentItem": {"contextExternalToolId": "1", "custom": custom,
                                "report": {"custom": custom}}}
        ]}}}
        CASES.append((label + "-" + user, "ops_wave10.rs", "DOC_CREATE_TOPIC_WIDGET_PLAIN",
                      variables, S.get(user), "w"))

for user in ["teacher_pid", "student_pid", "outsider_pid", "logged_out"]:
    for label, query, variables in [
        ("renamed", "query Class($id: ID!) { c: legacyNode(type: Course, _id: $id) { ... on Course { name _id } } }", {"id": S["course"]}),
        ("invalid", "query Class($id: ID!) { c: legacyNode(type: Course, _id: $id) { ... on Course { name } } }", {"id": False}),
        ("literal", '{ c: legacyNode(type: Course, _id: "%s") { ... on Course { name } } }' % S["course"], {}),
        ("numeric", '{ c: legacyNode(type: Course, _id: %s) { ... on Course { _id } } }' % S["course"], {}),
    ]:
        CASES.append((label + "-" + user, None, query, variables, S.get(user), "w"))
