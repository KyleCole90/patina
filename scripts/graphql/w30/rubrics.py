"""Rubrics: account rubric lists."""
import base64
CASES = []
rel = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
R, AR = str(S["root"]), str(S["account_rubric"])
ad, t = S["admin_pid"], S["teacher_pid"]
ar = UI("AccountRubricsQuery", "plain")
sr = UI("SharedAccountRubricQuery", "plain")
for w, pid in [("admin", ad), ("teacher", t), ("student", S["student_pid"]), ("anon", None)]:
    CASES.append((f"list-{w}", ar, {"accountId": R}, pid))
    CASES.append((f"shared-{w}", sr, {"accountId": R, "rubricId": AR}, pid))
CASES += [
    ("list-relay", ar, {"accountId": rel("Account", R)}, ad),
    ("list-wrong-type", ar, {"accountId": rel("Course", R)}, ad),
    ("list-garbage", ar, {"accountId": "x!"}, ad),
    ("list-missing", ar, {"accountId": "999999"}, ad),
    ("list-page", ar, {"accountId": R, "after": "MQ"}, ad),
    ("shared-course-rubric", sr, {"accountId": R, "rubricId": str(S["rubric"])}, ad),
    ("shared-rubric-garbage", sr, {"accountId": R, "rubricId": "x!"}, ad),
    ("shared-rubric-relay", sr, {"accountId": R, "rubricId": rel("Rubric", AR)}, ad),
    ("list-deleted", ar, {"accountId": R}, ad, "w", f"UPDATE rubrics SET workflow_state = 'deleted' WHERE id = {AR};"),
    ("list-bad-data", ar, {"accountId": R}, ad, "w", f"UPDATE rubrics SET data = NULL WHERE id = {AR};"),
    ("shared-bad-data", sr, {"accountId": R, "rubricId": AR}, ad, "w", f"UPDATE rubrics SET data = NULL WHERE id = {AR};"),
]
for form in ("plain", "apollo"):
    fr = UI("FeaturesRubricQuery", form)
    for w, pid in [("teacher", t), ("student", S["student_pid"]), ("outsider", S["outsider_pid"]), ("admin", ad), ("anon", None)]:
        CASES.append((f"features-{form}-{w}", fr, {"id": str(S["rubric"])}, pid))
    CASES += [
        (f"features-{form}-account", fr, {"id": AR}, ad),
        (f"features-{form}-relay", fr, {"id": rel("Rubric", S["rubric"])}, t),
        (f"features-{form}-garbage", fr, {"id": "x!"}, t),
        (f"features-{form}-missing", fr, {"id": "999999"}, t),
    ]
fr = UI("FeaturesRubricQuery", "plain")
CASES += [
    ("features-unassessed", fr, {"id": str(S["rubric"])}, t, "w", "DELETE FROM rubric_assessments;"),
    ("features-draft", fr, {"id": str(S["rubric"])}, t, "w", f"UPDATE rubrics SET workflow_state = 'draft' WHERE id = {S['rubric']};"),
    ("features-bad-data", fr, {"id": str(S["rubric"])}, t, "w", f"UPDATE rubrics SET data = NULL WHERE id = {S['rubric']};"),
]

# empty variables: Rails' variable errors (the cp29 sweep's replay)
for _k in ['AccountRubricsQuery:plain', 'FeaturesRubricQuery:apollo', 'FeaturesRubricQuery:plain', 'SharedAccountRubricQuery:plain']:
    _p = _k.split(':', 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, S["teacher_pid"], "w"))
