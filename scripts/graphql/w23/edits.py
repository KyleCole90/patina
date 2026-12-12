"""Additional cases for the w23 dates fixture after seed.rb."""
import base64
import copy
from runpy import run_path

dates = run_path("dates.py", init_globals={"S": S})
v, t = dates["v"], S["teacher_pid"]
file, create, update = dates["file"], dates["create"], dates["update"]
new = dates["CASES"][0][3]
CASES = []


def edit(label, topic="u1", pid=t, sql="", **fields):
    CASES.append((label, file, update, dict(discussionTopicId=str(S[topic]), **fields), pid, "w", sql))


def relay(kind, key):
    return base64.b64encode(f"{kind}-{S[key]}".encode()).decode()


for key in ("partial_anonymity", "full_anonymity", "off"):
    edit("anonymous-" + key, anonymousState=key)
edit("anonymous-clear", sql=f"UPDATE discussion_topics SET anonymous_state='full_anonymity' WHERE id={S['u1']}", anonymousState="off")
edit("anonymous-reply", "reply_topic", anonymousState="full_anonymity")
edit("anonymous-group", anonymousState="partial_anonymity", groupCategoryId=str(S["group"]))
edit("anonymous-student", pid=S["student_pid"], anonymousState="full_anonymity")
edit("anonymous-outsider", pid=S["outsider_pid"], anonymousState="full_anonymity")
edit("anonymous-logged-out", pid=None, anonymousState="full_anonymity")
edit("visibility", onlyVisibleToOverrides=True)
edit("visibility-clear", sql=f"UPDATE discussion_topics SET only_visible_to_overrides=true WHERE id={S['u1']}", onlyVisibleToOverrides=False)
edit("file-lock", "file_topic", locked=True)
edit("file-delay", "file_topic", delayedPostAt="2027-01-01T00:00:00Z")
future = f"UPDATE discussion_topics SET delayed_post_at='2027-01-01',unlock_at='2027-01-01',workflow_state='post_delayed' WHERE id={S['file_topic']}; UPDATE attachments SET locked=true WHERE id={S['file_id']}"
edit("file-unlock", "file_topic", sql=future, published=True, delayedPostAt=None)
edit("file-same", "file_topic", sql=future, published=True, delayedPostAt="2027-01-01T00:00:00Z")
edit("file-changed-lock", "file_topic", sql=future, published=True, lockAt="2027-02-01T15:30:00Z")
edit("file-hidden", "file_topic", sql=f"UPDATE attachments SET file_state='hidden' WHERE id={S['file_id']}", delayedPostAt="2027-01-01T00:00:00Z")
edit("file-missing", "file_topic", fileId="99999991")
edit("file-foreign", fileId=str(S["file_id"]))
for label, course in (("course-mismatch", "9999999"), ("course-int", S["course"]), ("course-relay", relay("Course", "course")),
                      ("course-type", relay("User", "student_id")), ("course-invalid", "...")):
    CASES.append((label, file, create, dict(new, assignment=dict(new["assignment"], courseId=course)), t, "w"))
for label, oid, sid in (("override", str(S["override"]), str(S["student_id"])), ("override-int", S["override"], S["student_id"]),
                        ("override-relay", relay("AssignmentOverride", "override"), relay("User", "student_id"))):
    item = {"id": oid, "studentIds": [sid], "dueAt": "2027-05-01T15:00:00Z"}
    CASES.append((label, file, update, v("g6", asg={"assignmentOverrides": [item]}), t, "w"))
CASES.append(("anonymous-graded", file, update, v("g1", top={"anonymousState": "full_anonymity"}), t, "w"))
for label, key in (("points", "pointsPossible"), ("due", "dueAt"), ("unlock", "unlockAt"), ("lock", "lockAt"), ("overrides", "assignmentOverrides"), ("none", None)):
    a = {k: val for k, val in new["assignment"].items() if k not in ("pointsPossible", "dueAt", "unlockAt", "lockAt", "assignmentOverrides")}
    a["forCheckpoints"] = True
    if key:
        a[key] = [{"studentIds": [str(S["student_id"])]}] if key == "assignmentOverrides" else new["assignment"][key]
    ck = [{"checkpointLabel": typ, "dates": [{"type": "everyone", "dueAt": None}], "pointsPossible": 5, "repliesRequired": 1}
          for typ in ("reply_to_topic", "reply_to_entry")]
    CASES.append(("checkpoint-" + label, file, create, dict(new, assignment=a, checkpoints=ck), t, "w"))
    if not key:
        too_many = copy.deepcopy(ck)
        too_many[0]["pointsPossible"] = 999999999
        CASES.append(("checkpoint-limit", file, create, dict(new, assignment=a, checkpoints=too_many), t, "w"))
        edit("checkpoint-edit-limit", checkpoints=too_many)
for label, field, value in (("context-type", "contextId", relay("Course", "course")), ("context-invalid", "contextId", "..."),
                            ("context-relay", "contextId", relay("Context", "course")), ("file-type", "fileId", relay("User", "student_id")),
                            ("file-invalid", "fileId", "..."), ("file-missing-graded", "fileId", "99999999"),
                            ("file-foreign-graded", "fileId", str(S["file_id"])), ("file-blank", "fileId", "")):
    CASES.append((label, file, create, dict(new, **{field: value}), t, "w"))
edit("file-unpublished", sql=f"UPDATE discussion_topics SET workflow_state='unpublished' WHERE id={S['file_topic']}", topic="file_topic", fileId=str(S["file_id"]))
edit("ignore-ungraded-overrides", topic="g1", assignment=v("g1")["assignment"], groupCategoryId=None, ungradedDiscussionOverrides=[])

edit("file-wrong-type", fileId=relay("User", "student_id"))
edit("file-blank-update", fileId="")
