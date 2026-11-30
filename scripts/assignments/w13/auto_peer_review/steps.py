mask = {"lti_context_id"}
new_id_paths = [("id",)]
A = "/api/v1/courses/{course}/assignments"
steps = [
    ("create auto", "POST", A, {"assignment": {"name": "APR New", "submission_types": ["online_text_entry"], "points_possible": 5,
                                              "due_at": "2031-05-06T07:00:00Z", "peer_reviews": True, "automatic_peer_reviews": True}}, "teacher"),
    ("create assign_at", "POST", A, {"assignment": {"name": "APR New2", "submission_types": ["online_text_entry"], "points_possible": 5,
                                                   "due_at": "2031-05-06T07:00:00Z", "peer_reviews": True, "automatic_peer_reviews": True,
                                                   "peer_reviews_assign_at": "2031-05-08T07:00:00Z"}}, "teacher"),
    ("update to auto", "PUT", A + "/{existing}", {"assignment": {"peer_reviews": True, "automatic_peer_reviews": True}}, "teacher"),
    ("update again", "PUT", A + "/{existing}", {"assignment": {"name": "APR Renamed"}}, "teacher"),
]
