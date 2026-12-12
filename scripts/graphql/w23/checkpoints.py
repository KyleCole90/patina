"""Nested lists, checkpoint parent validation and date behavior."""
from copy import deepcopy
from runpy import run_path

base = run_path("edits.py", init_globals={"S": S})
_, file, create, new, t, _ = next(c for c in base["CASES"] if c[0] == "checkpoint-none")
CASES = []


def case(label, *, sql="", assignment=None, **checkpoint):
    v = deepcopy(new)
    v["assignment"].update(assignment or {})
    for ck in v["checkpoints"]:
        ck.update(checkpoint)
    CASES.append((label, file, create, v, t, "w", sql))


case("local", sql=f"UPDATE users SET time_zone='America/New_York' WHERE id=(SELECT user_id FROM pseudonyms WHERE id={t})",
     dates={"type": "everyone", "dueAt": "2027-05-06T23:59:00"})
case("sis", assignment={"postToSis": True})
case("sis-due", assignment={"postToSis": True}, dates={"type": "everyone", "dueAt": "2027-05-06T04:59:00Z"})
case("wrong-flag", assignment={"forCheckpoints": False})
case("visible", assignment={"onlyVisibleToOverrides": True})
case("student", dates={"type": "override", "setType": "ADHOC", "studentIds": str(S["student_id"])})
case("no-set", dates={"type": "override"})
case("missing-student", dates={"type": "override", "setType": "ADHOC", "studentIds": "oops"})
case("no-dates", dates=[])
case("wrong-date", dates={"type": "override", "id": "123"})
case("unknown-field", unknown=True)
case("wrong-label", checkpointLabel="invalid")
case("wrong-points", pointsPossible="10")
case("duplicate", checkpointLabel="reply_to_topic")
for replies in (-1, 0, 2, 11, None):
    case("replies-" + str(replies), repliesRequired=replies)
    CASES[-1][3]["checkpoints"][0].pop("repliesRequired")
case("no-replies")
for ck in CASES[-1][3]["checkpoints"]:
    ck.pop("repliesRequired")
case("blank", assignment={"name": ""})
case("noname", assignment={"name": " "})
case("no-set-id", dates={"type": "override", "id": 123})
case("empty-list", dates={"type": "override", "setType": "ADHOC", "studentIds": []})
case("section-no-id", dates={"type": "override", "setType": "CourseSection"})
case("section-invalid", dates={"type": "override", "setType": "CourseSection", "setId": 9999999})
case("wrong-id", dates={"type": "override", "id": 123, "setType": "ADHOC", "studentIds": [str(S["student_id"])]})
for label in ("duplicate", "replies--1", "replies-0", "no-replies", "replies-11", "wrong-flag", "no-set", "no-set-id"):
    original = next(c[3] for c in CASES if c[0] == label)
    edit = deepcopy(original)
    for key in ("contextId", "contextType", "isAnonymousAuthor"):
        edit.pop(key, None)
    edit["discussionTopicId"] = str(S["u1"])
    for key in ("name", "courseId"):
        edit["assignment"].pop(key, None)
    CASES.append(("update-" + label, file, "DOC_UPDATE_TOPIC_APOLLO", edit, t, "w"))
