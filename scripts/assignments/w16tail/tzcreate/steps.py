import json, os
B = json.load(open(os.path.join(os.environ["STEPS_DIR"], "body.json")))
C = "/api/v1/courses/{course_id}/assignments"
def with_(**kw):
    b = json.loads(json.dumps(B)); b["assignment"].update(kw); return b
mask = {"secure_params", "lti_context_id", "html_url", "speed_grader_url", "submissions_download_url"}
new_id_paths = [("id",)]
steps = [
    ("spec create (peer reviews)", "POST", C, B, "teacher_pid"),
    ("local midnight due", "POST", C, with_(name="midnight", due_at="2031-03-10T05:00:00Z", peer_reviews="0", automatic_peer_reviews="0"), "teacher_pid"),
    ("local 23:59 due", "POST", C, with_(name="late", due_at="2031-07-11T03:59:00Z", lock_at="2031-07-12T04:00:00Z", peer_reviews="0", automatic_peer_reviews="0"), "teacher_pid"),
]
