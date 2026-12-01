accept = "text/html"
steps = []
for who in ["teacher", "student"]:
    steps += [
        (f"quizzes index {who}", "GET", "/courses/{course}/quizzes", None, who),
        (f"quiz show {who}", "GET", "/courses/{course}/quizzes/{quiz}", None, who),
        (f"syllabus {who}", "GET", "/courses/{course}/assignments/syllabus", None, who),
        (f"modules {who}", "GET", "/courses/{course}/modules", None, who),
        (f"collaborations {who}", "GET", "/courses/{course}/collaborations", None, who),
        (f"conferences {who}", "GET", "/courses/{course}/conferences", None, who),
        (f"topics {who}", "GET", "/courses/{course}/discussion_topics", None, who),
        (f"announcements {who}", "GET", "/courses/{course}/announcements", None, who),
        (f"topic {who}", "GET", "/courses/{course}/discussion_topics/{topic}", None, who),
        (f"course home {who}", "GET", "/courses/{course}", None, who),
    ]
mask = {"atom_feed_url"}
