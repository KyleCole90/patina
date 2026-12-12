"""A legacy node can miss every fragment and still have a sibling root field."""
from base64 import urlsafe_b64encode

CASES = []
for variant in ("PLAIN", "APOLLO"):
    for kind, key in (("User", S["student_id"]), ("Module", S["visible_module"]),
                      ("Assignment", S["g1_asg"]), ("Discussion", S["reply_topic"]),
                      ("User", "bad!"), ("Course", "bad!")):
        args = dict(type=kind, id=str(key))
        for query in ("CHILD", "FIND"):
            if query == "FIND":
                args = dict(args, includeGlobalRootGroup=True, rootGroupId="0")
            CASES.append((f"{variant}-{query}-{kind}-{key}", "ops_inbox_outcomes.rs",
                          f"DOC_OUTCOMES_{query}_GROUPS_{variant}", args, S["teacher_pid"], "w"))
    wrong = urlsafe_b64encode(b"Course-1").decode().rstrip("=")
    for root_id in ("bad!", wrong):
        args = dict(type="Course", id="0", rootGroupId=root_id, includeGlobalRootGroup=True)
        CASES.append((f"{variant}-{root_id}", "ops_inbox_outcomes.rs", f"DOC_OUTCOMES_FIND_GROUPS_{variant}",
                      args, S["teacher_pid"], "w"))
