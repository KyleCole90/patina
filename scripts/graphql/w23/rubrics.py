"""Probe Ruby truthiness, Float result coercion and non-list criteria."""
CASES = []
rid = S["rubric"]
for label, data in (
    ("normal", None),
    ("symbols", """
- :id: abc
  :points: ' 12.5pts'
  :mastery_points: n/a
  :criterion_use_range: 'false'
  :ignore_for_scoring: 0
  :ratings:
  - :id: x
    :points: ''
    :description: ok"""),
    ("str", "[{id: abc, points: ' 12.5pts', mastery_points: 'n/a', criterion_use_range: 'false', ignore_for_scoring: 0, ratings: [{id: x, points: '', description: ok}]}]"),
    ("big", "[{id: abc, points: !ruby/object:BigDecimal 18:0.125e2, ratings: []}]"),
    ("bool", "[{id: abc, points: false, ratings: []}]"),
    ("hash", "{id: a}"),
    ("str-list", "foo"),
    ("empty", "{}"),
    ("scalar", "47"),
    ("nil", "~"),
):
    sql = "" if not data else f"UPDATE rubrics SET data=$yaml$--- {data}\n$yaml$ WHERE id={rid}"
    for tag, doc, args in (
        ("preview", "RUBRIC_PREVIEW", {"id": str(rid)}),
        ("course", "COURSE_RUBRICS", {"courseId": str(S["course"])}),
        ("shared", "SHARED_COURSE_RUBRIC", {"courseId": str(S["course"]), "rubricId": str(rid)}),
    ):
        CASES.append((tag + "-" + label, "ops_inbox_outcomes.rs", "DOC_" + doc + "_PLAIN", args, S["teacher_pid"], "w", sql))
for role in ("student", "outsider", "logged-out"):
    CASES.append((role, "ops_inbox_outcomes.rs", "DOC_RUBRIC_PREVIEW_PLAIN", {"id": str(rid)}, S.get(role + "_pid"), "w"))
