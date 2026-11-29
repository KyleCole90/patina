accept = "text/html"
# small comment ids collide with digits inside these two
drop_env = {"current_user", "user_cache_key"}
steps = [
    ("teacher show", "GET", "/courses/{course}/assignments/{asg}", None, "teacher"),
    ("student show", "GET", "/courses/{course}/assignments/{asg}", None, "student"),
    ("peer show", "GET", "/courses/{course}/assignments/{asg}", None, "peer"),
    ("hidden index", "GET", "/courses/{hidden}/assignments", None, "student"),
]
main = True
