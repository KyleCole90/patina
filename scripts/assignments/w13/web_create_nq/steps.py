mask = {"lti_context_id", "id_x"}
U = "/courses/{course}/assignments"
def body(*extra):
    return [("assignment[title]", "NQ"), ("assignment[assignment_group_id]", "{group}"), ("quiz_lti", "1")] + list(extra)
steps = [
    ("graded quiz", "POST", U, body(("assignment[new_quizzes_quiz_type]", "graded_quiz"), ("assignment[new_quizzes_anonymous_submission]", "false")), "teacher"),
    ("ungraded survey anon", "POST", U, body(("assignment[new_quizzes_quiz_type]", "ungraded_survey"), ("assignment[new_quizzes_anonymous_submission]", "true")), "teacher"),
    ("graded survey", "POST", U, body(("assignment[new_quizzes_quiz_type]", "graded_survey")), "teacher"),
    ("no type", "POST", U, body(), "teacher"),
]
new_id_paths = [("assignment", "id")]
