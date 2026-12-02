"""Gate 1 cases for Area E: context_modules & module_items blueprint child restrictions."""

DB_QUERIES = [
    "SELECT id, name, require_sequential_progress, workflow_state FROM public.context_modules ORDER BY id",
    "SELECT id, title, indent, workflow_state FROM public.content_tags ORDER BY id",
    "SELECT id, title FROM public.assignments ORDER BY id",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]


def cases(s):
    cid = s["child_id"]
    return [
        # 1. API module update: locked settings -> 400; unlocked -> 200 + downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/modules/{s['cm2_id']}",
         {"module": {"require_sequential_progress": True}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}",
         {"module": {"name": "Renamed Mod 1", "require_sequential_progress": True}}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}",
         {"module": {"name": "Hacked"}}),
        (None, "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}",
         {"module": {"name": "Anon"}}),

        # 2. Web module update: locked settings vs unlocked
        ("teacher_session", "PUT", f"/courses/{cid}/modules/{s['cm2_id']}",
         {"context_module": {"require_sequential_progress": "1"}},
         {"Accept": "application/json"}),
        ("teacher_session", "PUT", f"/courses/{cid}/modules/{s['cm1_id']}",
         {"context_module": {"name": "Web Renamed Mod 1"}},
         {"Accept": "application/json"}),

        # 3. API module item update: title on locked content -> 400; indent on locked content -> 200; title on unlocked -> 200
        ("teacher", "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}/items/{s['ct_locked_id']}",
         {"module_item": {"title": "Cannot Rename"}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}/items/{s['ct_locked_id']}",
         {"module_item": {"indent": 2}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}/items/{s['ct_unlocked_id']}",
         {"module_item": {"title": "Renamed Unlocked Item"}}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}/items/{s['ct_unlocked_id']}",
         {"module_item": {"title": "Hacked"}}),
        (None, "PUT", f"/api/v1/courses/{cid}/modules/{s['cm1_id']}/items/{s['ct_unlocked_id']}",
         {"module_item": {"title": "Anon"}}),

        # 4. Web module item update: title on locked content vs unlocked
        ("teacher_session", "PUT", f"/courses/{cid}/modules/items/{s['ct_locked_id']}",
         {"content_tag": {"title": "Web Cannot Rename"}},
         {"Accept": "application/json"}),
        ("teacher_session", "PUT", f"/courses/{cid}/modules/items/{s['ct_unlocked_id']}",
         {"content_tag": {"title": "Web Renamed Item"}},
         {"Accept": "application/json"}),

        # 5. Master course info endpoint on child & master courses
        ("teacher_session", "GET", f"/courses/{cid}/modules/items/master_course_info", None, {"Accept": "application/json"}),
        ("teacher_session", "GET", f"/courses/{s['master_id']}/modules/items/master_course_info", None, {"Accept": "application/json"}),
    ]
