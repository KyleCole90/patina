accept = "text/html"
steps = [
    ("course home", "GET", "/courses/{course}", None, "teacher"),
    ("syllabus", "GET", "/courses/{course}/assignments/syllabus", None, "teacher"),
    ("modules", "GET", "/courses/{course}/modules", None, "teacher"),
]
