accept = "text/html"
main = True
drop_env = {"current_user", "user_cache_key"}
A = "/courses/{course}/assignments/"
steps = [
    ("s1 show", "GET", A + "{asg}", None, "s1"),
    ("s2 done show", "GET", A + "{asg}", None, "s2"),
    ("s1 item param", "GET", A + "{asg}?module_item_id={item}", None, "s1"),
    ("s1 other requirement", "GET", A + "{plain}", None, "s1"),
    ("teacher show", "GET", A + "{asg}", None, "teacher"),
]
