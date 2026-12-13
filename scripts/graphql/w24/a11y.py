"""The a11y scan guard on CreateDiscussionTopic (wave 24): the site
admin's additional resources flag alone schedules nothing."""
CASES = []
F = "ops_wave10.rs"


for label, ann in (("topic", False), ("ann", True)):
    v = {"contextId": str(S["course"]), "contextType": "Course", "title": "a11y", "message": "<p>m</p>",
         "published": True, "isAnnouncement": ann}
    CASES.append(("a11y-sa-only-" + label, F, "DOC_CREATE_TOPIC_PLAIN", v, S["teacher_pid"], "w"))
