"""Gate 1 cases for Area G: course_paces blueprint index_page + child update/destroy."""
import re


def mask(v):
    if isinstance(v, str):
        v = re.sub(r'"uuid":"[A-Za-z0-9]{40}"', '"uuid":"<seed>"', v)
        v = re.sub(r"course_[A-Za-z0-9]+\.ics", "course_<seed>.ics", v)
        return v
    if isinstance(v, list):
        return [mask(x) for x in v]
    if isinstance(v, dict):
        return {k: mask(x) for k, x in v.items()}
    return v


DB_QUERIES = [
    "SELECT id, workflow_state, exclude_weekends, hard_end_dates FROM public.course_paces ORDER BY id",
    "SELECT id, course_pace_id, module_item_id, duration FROM public.course_pace_module_items ORDER BY id",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]


def cases(s):
    cid = s["child_id"]
    return [
        # 1. Course pacing HTML index on master & child course
        ("teacher_session", "GET", f"/courses/{s['master_id']}/course_pacing", None),
        ("teacher_session", "GET", f"/courses/{cid}/course_pacing", None),
        ("outsider_session", "GET", f"/courses/{cid}/course_pacing", None),
        (None, "GET", f"/courses/{cid}/course_pacing", None),

        # 2. Update locked child pace (settings locked -> 422); update unlocked child pace + item duration -> 200 + downstream_changes
        ("teacher", "PUT", f"/api/v1/courses/{cid}/course_pacing/{s['cp_locked_id']}",
         {"course_pace": {"exclude_weekends": True}}),
        ("teacher", "PUT", f"/api/v1/courses/{cid}/course_pacing/{s['cp_unlocked_id']}",
         {"course_pace": {"exclude_weekends": True,
                          "course_pace_module_items_attributes": [{"id": s["cpmi_id"], "module_item_id": s["tag_id"], "duration": 5}]}}),
        ("outsider", "PUT", f"/api/v1/courses/{cid}/course_pacing/{s['cp_unlocked_id']}",
         {"course_pace": {"exclude_weekends": False}}),
        (None, "PUT", f"/api/v1/courses/{cid}/course_pacing/{s['cp_unlocked_id']}",
         {"course_pace": {"exclude_weekends": False}}),

        # 3. Destroy unlocked child pace -> 200 + manually_deleted
        ("teacher", "DELETE", f"/api/v1/courses/{cid}/course_pacing/{s['cp_del_id']}", None),
        ("outsider", "DELETE", f"/api/v1/courses/{cid}/course_pacing/{s['cp_unlocked_id']}", None),
        (None, "DELETE", f"/api/v1/courses/{cid}/course_pacing/{s['cp_unlocked_id']}", None),
    ]
