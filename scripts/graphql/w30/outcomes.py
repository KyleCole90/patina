"""Outcome settings: calculation methods and proficiency scales."""
import base64
CASES = []
rel = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
C, R = str(S["course"]), str(S["root"])
t, st, ad = S["teacher_pid"], S["student_pid"], S["admin_pid"]
who = [("teacher", t), ("student", st), ("outsider", S["outsider_pid"]), ("admin", ad), ("anon", None)]
for kind, ctx in (("Course", C), ("Account", R)):
    for what in ("OutcomeCalculation", "OutcomeProficiency"):
        d = UI(f"Get{kind}{what}", "apollo")
        for w, pid in who:
            CASES.append((f"{kind}-{what}-{w}", d, {"contextId": ctx}, pid))
        CASES += [
            (f"{kind}-{what}-relay", d, {"contextId": rel(kind, ctx)}, ad),
            (f"{kind}-{what}-garbage", d, {"contextId": "x!"}, ad),
            (f"{kind}-{what}-missing", d, {"contextId": "999999"}, ad),
        ]
    d = UI(f"Get{kind}OutcomeProficiency", "apollo")
    CASES.append((f"{kind}-prof-cursor", d, {"contextId": ctx, "proficiencyRatingsCursor": "MQ"}, ad))
ms = UI("GradebookCourseOutcomeMasteryScalesQuery", "plain")
for w, pid in who:
    CASES.append((f"mastery-{w}", ms, {"courseId": C}, pid))
CASES += [
    ("mastery-garbage", ms, {"courseId": "x!"}, t),
    ("mastery-no-course-method", ms, {"courseId": C}, t, "w",
     f"DELETE FROM outcome_calculation_methods WHERE context_type = 'Course'; DELETE FROM outcome_proficiency_ratings WHERE outcome_proficiency_id IN (SELECT id FROM outcome_proficiencies WHERE context_type = 'Course'); DELETE FROM outcome_proficiencies WHERE context_type = 'Course';"),
]
ro = UI("GetRubricOutcome", "plain")
O = str(S["outcome"])
for w, pid in who:
    CASES.append((f"rubric-outcome-{w}", ro, {"learningOutcomeId": O}, pid))
CASES += [
    ("rubric-outcome-relay", ro, {"learningOutcomeId": rel("LearningOutcome", O)}, t),
    ("rubric-outcome-garbage", ro, {"learningOutcomeId": "x!"}, t),
    ("rubric-outcome-missing", ro, {"learningOutcomeId": "999999"}, t),
]

# empty variables: Rails' variable errors (the cp29 sweep's replay)
for _k in ['GetAccountOutcomeCalculation:apollo', 'GetAccountOutcomeProficiency:apollo', 'GetCourseOutcomeCalculation:apollo', 'GetCourseOutcomeProficiency:apollo', 'GetRubricOutcome:plain', 'GradebookCourseOutcomeMasteryScalesQuery:plain']:
    _p = _k.split(':', 2)
    CASES.append((f"empty-{_k}", UI(*_p), {}, S["teacher_pid"], "w"))
