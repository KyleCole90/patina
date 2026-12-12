"""Non-Hash GraphQL variables for documents with a declared variable."""
CASES = []
for name, v in (("integer", 2), ("float", 1.5), ("string", "123"), ("list", []), ("list-value", ["foo"]), ("true", True), ("false", False), ("null", None)):
    CASES.append((name, "ops_inbox_outcomes.rs", "DOC_RUBRIC_PREVIEW_PLAIN", v, S["teacher_pid"], "w"))
for n in (51, 100, 101):
    CASES.append((f"bad-list-{n}", "ops_reads.rs", "DOC_GET_PROGRESS_OVERVIEW",
                  {"courseIds": [False] * n}, S["teacher_pid"], "w"))
for n in (5, True, [], {}):
    CASES.append((f"date-{n}", "ops_wave10.rs", "DOC_CREATE_TOPIC_APOLLO",
                  dict(contextId=str(S["course"]), contextType="Course", lockAt=n), S["teacher_pid"], "w"))
CASES.append(("float-id", "ops_modules.rs", "DOC_GET_MODULES",
              {"courseId": 1e20}, S["teacher_pid"], "w"))
