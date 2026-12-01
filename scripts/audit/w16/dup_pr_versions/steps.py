A = "/api/v1/courses/{course}/assignments"
steps = [
    ("create with peer review", "POST", A, [("assignment[name]", "New PR"), ("assignment[points_possible]", "4"), ("assignment[submission_types][]", "online_text_entry"),
        ("assignment[assignment_group_id]", "{ag}"), ("assignment[peer_reviews]", "true"), ("assignment[peer_review][points_possible]", "2"), ("assignment[peer_review][grading_type]", "points")], "teacher"),
    ("update adds peer review", "PUT", A + "/{pr}", [("assignment[peer_review][points_possible]", "5"), ("assignment[peer_review][grading_type]", "points")], "teacher"),
    ("update peer review points", "PUT", A + "/{pr}", [("assignment[peer_review][points_possible]", "6")], "teacher"),
    ("duplicate assignment", "POST", A + "/{dup}/duplicate", None, "teacher"),
    ("duplicate module", "POST", "/api/v1/courses/{course}/modules/{mod}/duplicate", None, "teacher"),
]
mask = {"new_positions", "speed_grader_url", "context_module_id", "id", "html_url", "url", "assignment_id", "content_id", "page_id", "module_id", "items_url", "discussion_topic", "submissions_download_url", "lti_context_id", "peer_review_sub_assignment"}
