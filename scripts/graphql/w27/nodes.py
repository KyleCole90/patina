# Run with graphql/w22/probe.py after nodes.rb and probe.py --snap.
CASES = []
for kind in ["Group", "Section", "Enrollment", "Conversation", "Submission", "File", "Folder"]:
    for role in ["teacher_pid", "student_pid", "outsider_pid", "logged_out"]:
        # UI learning-outcomes query with a node outside its inline fragments.
        CASES.append((kind + "-" + role, "ops_inbox_outcomes.rs", "DOC_OUTCOMES_CHILD_GROUPS_APOLLO",
                      {"type": kind, "id": str(S[kind.lower()])}, S.get(role), "w"))
        CASES.append((kind + "-identity-" + role, None,
                      "query Identity($type: NodeType!, $id: ID!) { legacyNode(type: $type, _id: $id) { id __typename } }",
                      {"type": kind, "id": str(S[kind.lower()])}, S.get(role), "w"))
