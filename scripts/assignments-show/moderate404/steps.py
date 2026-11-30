accept = "text/html"
full = True
steps = [
    ("teacher not moderated", "GET", "/courses/{course}/assignments/{plain}/moderate", None, "teacher"),
    ("teacher unpublished", "GET", "/courses/{course}/assignments/{unpub}/moderate", None, "teacher"),
    ("student not moderated", "GET", "/courses/{course}/assignments/{plain}/moderate", None, "s1"),
]
