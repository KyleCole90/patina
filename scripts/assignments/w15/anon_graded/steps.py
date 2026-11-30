T = "/api/v1/courses/{course}/discussion_topics"
spec_asg = {
    "assignment_overrides": [],
    "turnitin_settings": {"s_paper_check": False, "originality_report_visibility": "immediate", "internet_check": False,
                          "exclude_biblio": False, "exclude_quoted": False, "journal_check": False,
                          "exclude_small_matches_value": 0, "submit_papers_to": True},
    "hidden": False, "unpublishable": True, "only_visible_to_overrides": False, "set_assignment": "1",
    "points_possible": 0, "grading_type": "points", "grading_standard_id": "", "assignment_group_id": "1",
    "peer_reviews": "0", "automatic_peer_reviews": "0", "peer_review_count": 0, "peer_reviews_assign_at": None,
    "intra_group_peer_reviews": "0", "lock_at": None, "unlock_at": None, "due_at": None,
}
base = {"title": "test title", "message": "test <b>message</b>", "discussion_type": "threaded"}
def anon(**kw):
    d = dict(base, anonymous_state="full_anonymity"); d.update(kw); return d
steps = [
    ("spec body", "POST", T, anon(assignment=spec_asg), "teacher"),
    ("partial, no set_assignment", "POST", T, anon(anonymous_state="partial_anonymity", assignment={"points_possible": 5}), "teacher"),
    ("set_assignment null", "POST", T, anon(assignment={"set_assignment": None, "points_possible": 5}), "teacher"),
    ("set_assignment 0 int", "POST", T, anon(assignment={"set_assignment": 0, "points_possible": 5}), "teacher"),
    ("group + graded", "POST", T, anon(group_category_id="{gc}", assignment={"points_possible": 5}), "teacher"),
    ("student graded anon", "POST", T, anon(assignment={"points_possible": 5}), "student"),
    ("bad anon state graded", "POST", T, dict(base, message="plain", anonymous_state="bogus", assignment={"set_assignment": "1", "points_possible": 5, "assignment_group_id": "{group}"}), "teacher"),
    ("set_assignment false", "POST", T, anon(assignment={"set_assignment": False}), "teacher"),
    ("set_assignment '0'", "POST", T, anon(title="t2", assignment={"set_assignment": "0"}), "teacher"),
    ("list", "GET", T + "?per_page=50", None, "teacher"),
]
mask = {"id", "speed_grader_url", "submissions_download_url", "html_url", "url", "topic_id", "assignment_id", "subscription_hold", "last_reply_at"}
