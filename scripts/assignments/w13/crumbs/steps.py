accept = "text/html"
crumbs = True
C = "/courses/{course}"
steps = [(f"{p} {w}", "GET", C + p, None, w) for w in ("teacher", "student") for p in (
    "/assignments", "/assignments/{asg}", "/assignments/{asg}/edit", "/assignments/new", "/assignments/{pr}/peer_reviews",
    "/assignments/{mod}/moderate", "/assignments/syllabus", "/assignments/{asg}/rubric", "/assignments/{asg}/submissions/{student_user}",
)]
