accept = "text/html"
extract = r'<aside id="right-side">.*?</aside>'
steps = [
    ("course home s1 (to do)", "GET", "/courses/{course_id}", None, "s1_pid"),
    ("course home teacher", "GET", "/courses/{course_id}", None, "teacher_pid"),
]
