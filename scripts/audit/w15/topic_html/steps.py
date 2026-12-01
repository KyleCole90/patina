MSG = '<p>Read <a href="https://example.com/x">this</a> &amp; <strong>reply</strong></p>'
steps = [
    ("graded create", "POST", "/api/v1/courses/{course}/discussion_topics",
     {"title": "Graded HTML", "message": MSG, "published": True, "assignment": {"points_possible": 5, "assignment_group_id": "{group}"}}, "teacher"),
]
mask = {"id", "assignment_id", "discussion_topic_id", "url", "html_url", "secure_params", "lti_context_id", "posted_at", "last_reply_at", "created_at", "updated_at", "uuid"}
