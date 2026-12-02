"""Gate 1 cases for Area C: DiscussionTopics blueprint child create, update, destroy."""

DB_QUERIES = [
    "SELECT id, title, message, pinned, workflow_state FROM public.discussion_topics ORDER BY id",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]


def cases(s):
    cid = s["child_id"]
    return [
        # 1. Create a new discussion topic in a blueprint child course (non-child content)
        ("teacher", "POST", f"/api/v1/courses/{cid}/discussion_topics",
         {"title": "Local Child Topic", "message": "<p>local</p>", "published": True}),
        ("outsider", "POST", f"/api/v1/courses/{cid}/discussion_topics",
         {"title": "Outsider Topic", "message": "<p>no</p>"}),
        (None, "POST", f"/api/v1/courses/{cid}/discussion_topics",
         {"title": "Anon Topic", "message": "<p>no</p>"}),

        # 2. Update locked topic (content locked -> 400 Reporter errors)
        ("teacher", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['t_locked_id']}",
         {"title": "New Title", "message": "<p>new</p>"}),
        # Update content-only locked topic: settings (pinned) allowed, marks downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['t_content_only_id']}",
         {"pinned": True}),
        # Update content-only locked topic: message blocked
        ("teacher", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['t_content_only_id']}",
         {"message": "<p>blocked</p>"}),
        # Update unlocked child topic: allowed, marks downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['t_unlocked_id']}",
         {"title": "Updated Unlocked", "message": "<p>updated</p>"}),
        # Unauthorized + logged-out update
        ("student", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['t_unlocked_id']}",
         {"title": "Student Edit"}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['t_unlocked_id']}",
         {"title": "Outsider Edit"}),
        (None, "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['t_unlocked_id']}",
         {"title": "Anon Edit"}),

        # 3. Destroy locked -> 401, content-only locked -> 401, unlocked -> 200 + manually_deleted
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/discussion_topics/{s['t_locked_id']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/discussion_topics/{s['t_content_only_id']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/discussion_topics/{s['t_del_unlocked_id']}", None),
        ("student", "DELETE", f"/api/v1/courses/{cid}/discussion_topics/{s['t_unlocked_id']}", None),
        ("outsider", "DELETE", f"/api/v1/courses/{cid}/discussion_topics/{s['t_unlocked_id']}", None),
        (None, "DELETE", f"/api/v1/courses/{cid}/discussion_topics/{s['t_unlocked_id']}", None),
    ]
