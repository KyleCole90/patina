"""Gate 1 cases for Area D: assignments, assignment_groups, learning_object_dates blueprint fallbacks."""

DB_QUERIES = [
    "SELECT id, title, description, points_possible, assignment_group_id, due_at, unlock_at, lock_at, workflow_state FROM public.assignments ORDER BY id",
    "SELECT id, name, group_weight, rules FROM public.assignment_groups ORDER BY id",
    "SELECT id, unlock_at, lock_at FROM public.wiki_pages ORDER BY id",
    "SELECT id, unlock_at, lock_at, delayed_post_at FROM public.discussion_topics ORDER BY id",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]


def cases(s):
    cid = s["child_id"]
    return [
        # 1. Assignment update: locked content -> 400; content-only locked changing points -> 200 + downstream_changes; unlocked -> 200 + downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_locked_id']}",
         {"assignment": {"name": "Blocked Name", "points_possible": 20}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_content_id']}",
         {"assignment": {"points_possible": 25}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}",
         {"assignment": {"name": "Updated Unlocked", "points_possible": 15}}),
        ("student", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}",
         {"assignment": {"name": "Student Edit"}}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}",
         {"assignment": {"name": "Outsider Edit"}}),
        (None, "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}",
         {"assignment": {"name": "Anon Edit"}}),

        # 2. Assignment destroy: locked -> 401; content-only locked -> 401; unlocked -> 200 + manually_deleted
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/assignments/{s['ca_locked_id']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/assignments/{s['ca_content_id']}", None),
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/assignments/{s['ca_del_id']}", None),
        ("outsider", "DELETE", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}", None),
        (None, "DELETE", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}", None),

        # 3. AssignmentGroup update: locked group_weight -> 400; unlocked -> 200 + downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/assignment_groups/{s['cg1_id']}",
         {"group_weight": 80}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/assignment_groups/{s['cg2_id']}",
         {"group_weight": 60}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/assignment_groups/{s['cg2_id']}",
         {"group_weight": 99}),
        (None, "PUT", f"/api/v1/courses/{cid}/assignment_groups/{s['cg2_id']}",
         {"group_weight": 99}),

        # 4. reorder_assignments moving child assignment across groups -> marks assignment_group_id
        ("teacher_session", "POST", f"/courses/{cid}/assignment_groups/{s['cg2_id']}/reorder",
         {"order": str(s["ca_unlocked_id"])}, {"Accept": "application/json"}),
        ("outsider_session", "POST", f"/courses/{cid}/assignment_groups/{s['cg2_id']}/reorder",
         {"order": str(s["ca_unlocked_id"])}, {"Accept": "application/json"}),
        (None, "POST", f"/courses/{cid}/assignment_groups/{s['cg2_id']}/reorder",
         {"order": str(s["ca_unlocked_id"])}, {"Accept": "application/json"}),

        # 5. learning_object_dates update: assignment, page, discussion (locked -> 401, unlocked -> 200 + downstream_changes)
        ("teacher", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_locked_id']}/date_details",
         {"due_at": "2026-06-01T12:00:00Z"}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}/date_details",
         {"due_at": "2026-06-01T12:00:00Z", "unlock_at": "2026-05-10T12:00:00Z"}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/pages/{s['cp_dates_id']}/date_details",
         {"unlock_at": "2026-05-10T12:00:00Z"}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/pages/{s['cp_dates_u_id']}/date_details",
         {"unlock_at": "2026-05-10T12:00:00Z"}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['ct_dates_id']}/date_details",
         {"lock_at": "2026-06-15T12:00:00Z"}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/discussion_topics/{s['ct_dates_u_id']}/date_details",
         {"lock_at": "2026-06-15T12:00:00Z"}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}/date_details",
         {"due_at": "2026-06-01T12:00:00Z"}),
        (None, "PUT", f"/api/v1/courses/{cid}/assignments/{s['ca_unlocked_id']}/date_details",
         {"due_at": "2026-06-01T12:00:00Z"}),
    ]
