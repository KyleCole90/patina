accept = "text/html"
env_keys = ["ASSIGNMENT_OVERRIDES", "DISCUSSION_TOPIC", "SECTION_LIST"]
mask = set()
steps = [
    ("graded edit", "GET", "/courses/{course}/discussion_topics/{topic}/edit", None, "teacher"),
    ("ungraded edit", "GET", "/courses/{course}/discussion_topics/{topic2}/edit", None, "teacher"),
]
