"""Use w22/seed.rb and run FULL=1 python3 ../w22/probe.py dates.py from here."""
from pathlib import Path
from runpy import run_path

base = run_path(str(Path("../w22/cases.py")), init_globals={"S": S})
v, t = base["v"], S["teacher_pid"]
file = "ops_wave10.rs"
create, update = "DOC_CREATE_TOPIC_APOLLO", "DOC_UPDATE_TOPIC_APOLLO"
CASES = []


def dates(label, top, assignment, pid=t):
    edit = v("u1", top=top, asg=assignment, drop=("setAssignment",))
    new = {k: val for k, val in edit.items() if k not in ("discussionTopicId", "removeAttachment", "notifyUsers")}
    new.update(contextId=str(S["course"]), contextType="Course", isAnonymousAuthor=False,
               anonymousState=None, assignment=dict(edit["assignment"], courseId=str(S["course"]), name=edit["title"]))
    CASES.append(("create-" + label, file, create, new, pid, "w"))
    CASES.append(("convert-" + label, file, update, edit, pid, "w"))


future = {"unlockAt": "2027-02-01T00:00:00Z", "lockAt": "2027-03-01T06:00:00Z", "dueAt": "2027-02-15T00:00:00Z"}
delayed = {"delayedPostAt": "2027-01-01T00:00:00Z", "lockAt": "2027-03-03T12:00:00Z"}
dates("future", {}, future)
dates("two-jobs", delayed, future)
dates("clear", delayed, {})
dates("past", {}, {"lockAt": "2026-01-01T07:00:00Z"})
dates("midnight", {}, {"lockAt": "2027-02-01T00:00:00Z"})
dates("matching", {"delayedPostAt": future["unlockAt"], "lockAt": future["lockAt"]}, future)
dates("student", {}, future, S["student_pid"])
dates("outsider", {}, future, S["outsider_pid"])
dates("logged-out", {}, future, None)
dates("bare", {}, {"unlockAt": "2027-01-03", "lockAt": "2027-01-07"})
dates("compact", {"delayedPostAt": "20270105"}, {"unlockAt": "20270106T103000"})
dates("invalid", {}, {"unlockAt": "bad-date"})
dates("offset", {"lockAt": "2026-07-01T12:00-06:00"}, {"lockAt": "2027-01-06T12:00:00-0500"})
dates("local", {"delayedPostAt": "2027-01-01T20:00"}, {"unlockAt": "2027-01-06T10:30:00"})
for i in (-1, -2):
    CASES[i] += (f"UPDATE users SET time_zone = 'America/New_York' WHERE id = (SELECT user_id FROM pseudonyms WHERE id = {t});",)
