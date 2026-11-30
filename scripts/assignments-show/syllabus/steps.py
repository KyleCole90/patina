accept = "text/html"
main = True
drop_env = {"current_user", "user_cache_key"}
steps = [
    ("teacher file link", "GET", "/courses/{course}/assignments/syllabus", None, "teacher"),
    ("student file link", "GET", "/courses/{course}/assignments/syllabus", None, "s1"),
    ("teacher mixed body", "GET", "/courses/{c2}/assignments/syllabus", None, "teacher"),
    ("student mixed body", "GET", "/courses/{c2}/assignments/syllabus", None, "s1"),
]
