A = "/api/v1/courses/{course}/assignments"
steps = [
    ("student 403", "DELETE", A + "/{asg}", None, "student"),
    ("delete quiz assignment", "DELETE", A + "/{asg}", None, "teacher"),
    ("delete again", "DELETE", A + "/{asg}", None, "teacher"),
    ("moduled quiz", "DELETE", A + "/{asg2}", None, "teacher"),
    ("quizzes list", "GET", "/api/v1/courses/{course}/quizzes", None, "teacher"),
]
