"""Batch-loader keys versus the IDs that Active Record casts for WHERE."""
from base64 import urlsafe_b64encode

CASES = []


def relay(kind, value):
    return urlsafe_b64encode(f"{kind}-{value}".encode()).decode().rstrip("=")


def probe(label, name, file, args):
    CASES.append((label, file + ".rs", "DOC_" + name, args, S["teacher_pid"], "w"))


for index, suffix in enumerate(("extra", "", "\n", "99extra")):
    val = str(S["modules_course"]) + suffix
    cid = relay("Course", val)
    probe(f"root-{index}", "GET_MODULES", "ops_modules", dict(courseId=cid))
    probe(f"list-{index}", "GET_PROGRESS_OVERVIEW", "ops_reads", dict(courseIds=[cid]))
    probe(f"student-{index}", "GRADEBOOK_STUDENT", "ops_grading",
          dict(courseId=str(S["modules_course"]), userId=relay("User", str(S["student_id"]) + suffix)))
    probe(f"module-{index}", "GET_MODULE_ITEM_TITLES", "ops_modules",
          dict(moduleId=str(S["visible_module"]) + suffix))
for kind, value in (("Course", S["course"]), ("User", S["student_id"]), ("Course", 0),
                    ("Discussion", S["reply_topic"]), ("Module", S["visible_module"]), ("Assignment", S["g1_asg"])):
    rid = relay(kind, value)
    probe(f"node-{kind}-{value}", "NEXT_SUBMISSION_PLAIN", "ops_grading", dict(submissionID=rid))
    probe(f"apollo-{kind}-{value}", "NEXT_SUBMISSION_APOLLO", "ops_grading", dict(submissionID=rid))
for cid in ("bad!", "9223372036854775855", "broken", "1~2"):
    probe("invalid-" + cid, "GET_MODULES", "ops_modules", dict(courseId=cid))
