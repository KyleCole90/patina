P = "/courses/{course_id}/assignments/{%s}/assign_peer_reviews"
# the spec's XHR form; the response lists the requests in random order
sort = {None: "*"}
steps = [
    ("student refused", "POST", P % "asg_id", [("peer_review_count", "01")], "s1_pid"),
    ("spec: two students, one each", "POST", P % "asg_id", [("peer_review_count", "01")], "teacher_pid"),
]
mask = {"id", "asset_id", "assessor_asset_id"}
