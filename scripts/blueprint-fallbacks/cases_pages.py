"""Gate 1 cases for Area B: WikiPages blueprint child update, destroy, revert."""

DB_QUERIES = [
    "SELECT id, title, url, body, editing_roles, workflow_state FROM public.wiki_pages ORDER BY id",
    "SELECT versionable_type, versionable_id, number FROM public.versions ORDER BY versionable_id, number",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]


def cases(s):
    cid = s["child_id"]
    return [
        # 1. Update locked page (content locked -> 400 base error)
        ("teacher", "PUT", f"/api/v1/courses/{cid}/pages/{s['p_locked_url']}",
         {"wiki_page": {"title": "Changed Title", "body": "<p>changed</p>"}}),
        # Update content-only locked page: editing_roles (settings) is allowed, marks downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/pages/{s['p_content_only_url']}",
         {"wiki_page": {"editing_roles": "students"}}),
        # Update content-only locked page: body is blocked
        ("teacher", "PUT", f"/api/v1/courses/{cid}/pages/{s['p_content_only_url']}",
         {"wiki_page": {"body": "<p>blocked</p>"}}),
        # Update unlocked child page: allowed, marks downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}",
         {"wiki_page": {"body": "<p>updated unlocked</p>"}}),
        # Unauthorized + logged-out update
        ("student", "PUT", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}",
         {"wiki_page": {"body": "<p>student</p>"}}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}",
         {"wiki_page": {"body": "<p>outsider</p>"}}),
        (None, "PUT", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}",
         {"wiki_page": {"body": "<p>anon</p>"}}),

        # 2. Revert locked page -> 400 base error; revert unlocked page -> 200 + downstream_changes
        ("teacher", "POST", f"/api/v1/courses/{cid}/pages/{s['p_locked_url']}/revisions/1", None),
        ("teacher", "POST", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}/revisions/1", None),
        ("outsider", "POST", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}/revisions/1", None),
        (None, "POST", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}/revisions/1", None),

        # 3. Delete locked page -> 401; delete content-only locked page -> 401 (editing_restricted?(:any)!); delete unlocked -> 200 + manually_deleted
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/pages/{s['p_locked_url']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/pages/{s['p_content_only_url']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/pages/{s['p_del_unlocked_url']}", None),
        ("student", "DELETE", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}", None),
        ("outsider", "DELETE", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}", None),
        (None, "DELETE", f"/api/v1/courses/{cid}/pages/{s['p_unlocked_url']}", None),
    ]
