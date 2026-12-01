D = "/courses/{course_id}/assignments/{%s}"
mask = {"secure_params", "lti_context_id"}
steps = [
    ("student refused", "DELETE", D % "plain_id", None, "student_pid"),
    ("calendar delete checkpointed", "DELETE", D % "cp_id", [("which", "one")], "teacher_pid"),
    ("plain destroy", "DELETE", D % "plain_id", None, "teacher_pid"),
]
