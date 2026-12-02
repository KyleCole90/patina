"""Gate 1 cases for Area F: courses#show wiki master/child + courses#update blueprint."""
import re


def mask(v):
    if isinstance(v, str):
        v = re.sub(r"enrollment_[A-Za-z0-9]+\.atom", "enrollment_<seed>.atom", v)
        v = re.sub(r"course_[A-Za-z0-9]+\.ics", "course_<seed>.ics", v)
        return v
    if isinstance(v, list):
        return [mask(x) for x in v]
    if isinstance(v, dict):
        return {k: mask(x) for k, x in v.items()}
    return v


DB_QUERIES = [
    "SELECT id, name, workflow_state, syllabus_body, settings FROM public.courses ORDER BY id",
    "SELECT id, course_id, workflow_state, default_restrictions, use_default_restrictions_by_type, default_restrictions_by_type FROM public.master_courses_master_templates ORDER BY id",
    "SELECT id, master_template_id, child_course_id, workflow_state FROM public.master_courses_child_subscriptions ORDER BY id",
    "SELECT id, content_type, content_id, restrictions, use_default_restrictions FROM public.master_courses_master_content_tags ORDER BY id",
    "SELECT id, content_type, content_id, migration_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY id",
    "SELECT id, migration_id FROM public.assignments ORDER BY id",
]


def cases(s):
    return [
        # 1. courses#show wiki front page on master & child course
        ("teacher_session", "GET", f"/courses/{s['master_id']}", None),
        ("teacher_session", "GET", f"/courses/{s['child_id']}", None),
        ("student_session", "GET", f"/courses/{s['child_id']}", None),
        ("outsider_session", "GET", f"/courses/{s['master_id']}", None),
        (None, "GET", f"/courses/{s['master_id']}", None),

        # 2. child course syllabus_body update -> clears syllabus_master_template_id + marks downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{s['child_id']}",
         {"course": {"syllabus_body": "<p>New Child Syllabus</p>"}}),
        ("outsider", "PUT", f"/api/v1/courses/{s['child_id']}",
         {"course": {"syllabus_body": "<p>Hacked</p>"}}),
        (None, "PUT", f"/api/v1/courses/{s['child_id']}",
         {"course": {"syllabus_body": "<p>Anon</p>"}}),

        # 3. offer blueprint course (single event + mixed event)
        ("admin", "PUT", f"/api/v1/courses/{s['master_unpub_id']}",
         {"course": {"event": "offer"}}),
        ("admin", "PUT", f"/api/v1/courses/{s['master_mixed_id']}",
         {"course": {"event": "offer", "name": "Master Mixed Published"}}),

        # 4. enable blueprint unauthorized (teacher without manage_master_courses)
        ("teacher", "PUT", f"/api/v1/courses/{s['c_student_id']}",
         {"course": {"blueprint": True}}),

        # 5. enable blueprint ineligible (why_cant_i_enable_master_course: child, student, observer)
        ("admin", "PUT", f"/api/v1/courses/{s['child_id']}",
         {"course": {"blueprint": True}}),
        ("admin", "PUT", f"/api/v1/courses/{s['c_student_id']}",
         {"course": {"blueprint": True}}),
        ("admin", "PUT", f"/api/v1/courses/{s['c_observer_id']}",
         {"course": {"blueprint": True}}),

        # 6. blueprint restrictions unauthorized, invalid restriction key, invalid content type
        ("teacher", "PUT", f"/api/v1/courses/{s['master_id']}",
         {"course": {"blueprint_restrictions": {"content": False}}}),
        ("admin", "PUT", f"/api/v1/courses/{s['master_id']}",
         {"course": {"blueprint_restrictions": {"bogus": True}}}),
        ("admin", "PUT", f"/api/v1/courses/{s['master_id']}",
         {"course": {"use_blueprint_restrictions_by_object_type": True,
                     "blueprint_restrictions_by_object_type": {"bogus_type": {"content": True}}}}),

        # 7. blueprint sync_default_restrictions (tightening + by_type + update existing by_type)
        ("admin", "PUT", f"/api/v1/courses/{s['master_id']}",
         {"course": {"blueprint_restrictions": {"content": True, "points": True}}}),
        ("admin", "PUT", f"/api/v1/courses/{s['master_id']}",
         {"course": {"use_blueprint_restrictions_by_object_type": True,
                     "blueprint_restrictions_by_object_type": {
                         "assignment": {"content": True, "due_dates": True},
                         "wiki_page": {"content": False},
                     }}}),
        ("admin", "PUT", f"/api/v1/courses/{s['master_id']}",
         {"course": {"blueprint_restrictions_by_object_type": {
                         "assignment": {"content": True, "due_dates": True, "points": True},
                         "wiki_page": {"content": True},
                     }}}),

        # 8. disable blueprint with active child subscriptions (destroy_subscriptions!)
        ("admin", "PUT", f"/api/v1/courses/{s['master_unpub_id']}",
         {"course": {"blueprint": False}}),
    ]
