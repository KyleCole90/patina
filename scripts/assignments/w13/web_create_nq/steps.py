mask = {"lti_context_id", "resource_link_id"}  # resource_link_id hashes the twin-specific ids
U = "/courses/{course}/assignments"
def body(*extra):
    return [("assignment[title]", "NQ"), ("assignment[assignment_group_id]", "{group}"), ("quiz_lti", "1")] + list(extra)
steps = [
    ("graded quiz", "POST", U, body(("assignment[new_quizzes_quiz_type]", "graded_quiz"), ("assignment[new_quizzes_anonymous_submission]", "false")), "teacher"),
    ("ungraded survey anon", "POST", U, body(("assignment[new_quizzes_quiz_type]", "ungraded_survey"), ("assignment[new_quizzes_anonymous_submission]", "true")), "teacher"),
    ("graded survey", "POST", U, body(("assignment[new_quizzes_quiz_type]", "graded_survey")), "teacher"),
    ("no type", "POST", U, body(), "teacher"),
] + [
    (f"api {t} {anon}", "POST", "/api/v1/courses/{course}/assignments",
     {"assignment": {"name": f"API {t}", "assignment_group_id": "{group}", "quiz_lti": True, "new_quizzes_quiz_type": t,
                     "new_quizzes_anonymous_submission": anon}}, "teacher")
    for t, anon in (("graded_quiz", False), ("ungraded_survey", True), ("graded_survey", None))
]
new_id_paths = [("assignment", "id"), ("id",)]
