"""Announcement#create_observer_alerts_job on CreateDiscussionTopic (wave 24)."""
CASES = []
F = "ops_wave10.rs"
t = S["teacher_pid"]
for label, course, extra in (
    ("linked", S["modules_course"], {}),
    ("linked-unpublished", S["modules_course"], {"published": False}),
    ("linked-delayed", S["modules_course"], {"delayedPostAt": "2026-06-01T00:00:00Z"}),
    ("none", S["course"], {}),
):
    v = {"contextId": str(course), "contextType": "Course", "title": "obs ann", "message": "m",
         "published": True, "isAnnouncement": True}
    v.update(extra)
    CASES.append(("ann-" + label, F, "DOC_CREATE_TOPIC_PLAIN", v, t, "w"))
