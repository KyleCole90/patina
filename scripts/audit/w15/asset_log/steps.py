# GETs only; the token step goes through a token, see run_tokens in check.sh
accept = "text/html"
steps = [
    ("show plain (rust serves)", "GET", "/courses/{course}/assignments/{plain}", None, "teacher"),
    ("show odd (falls back)", "GET", "/courses/{course}/assignments/{odd}", None, "teacher"),
]
drop_env = {"ASSIGNMENT_ID"}
