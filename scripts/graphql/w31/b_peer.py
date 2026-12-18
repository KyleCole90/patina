"""audit-b peer review: student peer review pages, allocation rules, teacher config."""
exec(open(__file__.replace("b_peer.py", "b_common.py")).read())
CASES = []
C, PR = str(S["course"]), str(S["pr_assignment"])
s1, s2 = str(S["student_id"]), str(S["student2_id"])
for n in ("GetPeerReviewAssignment", "GetReviewerSubmission"):
    d = UI(n)
    v = {"assignmentId": PR, "userId": s2}
    CASES += sweep(n, d, v)
    CASES += [(f"{n}-self", d, {"assignmentId": PR, "userId": s1}, ST),
              (f"{n}-s2", d, v, S["student2_pid"]),
              (f"{n}-nonpr", d, {"assignmentId": str(S["assignment"]), "userId": s2}, S["student2_pid"])]
    CASES += bad_ids(n, d, v, "assignmentId", "Assignment", S["student2_pid"])
    CASES += bad_ids(n, d, v, "userId", "User", S["student2_pid"])
for n in ("GetAssignedStudents", "GetAllocationRules", "GetPeerReviewConfiguration"):
    try:
        d = UI(n)
    except KeyError:
        continue
    import re
    vs = re.findall(r"\$(\w+)\s*:", d.split("{", 1)[0])
    v = {k: PR for k in vs if k.lower().endswith("assignmentid") or k == "id"}
    for k in vs:
        if k not in v and "course" in k.lower():
            v[k] = C
    CASES += sweep(n, d, v)
    if "assignmentId" in v:
        CASES += bad_ids(n, d, v, "assignmentId", "Assignment")
    CASES += [(f"{n}-vars-{'-'.join(vs)}", d, v, AD)]
for f, d in forms("GetCourseModulesForPeerReviews"):
    CASES += sweep(f"modules-pr-{f}", d, {"courseId": C})
    CASES += bad_ids(f"modules-pr-{f}", d, {"courseId": C}, "courseId", "Course", ST)
ca, ua, da = UI("CreateAllocationRule"), UI("UpdateAllocationRule"), UI("DeleteAllocationRule")
RULE = str(S["allocation_rule"])
base = {"assessorIds": [s2], "assesseeIds": [s1]}
for w, pid in [("teacher", T), ("ta", S["ta_pid"]), ("student", ST), ("admin", AD)]:
    CASES += [(f"create-rule-{w}", ca, {"input": {"assignmentId": PR, **base}}, pid, "w"),
              (f"update-rule-{w}", ua, {"input": {"ruleId": RULE, **base, "mustReview": False}}, pid, "w"),
              (f"delete-rule-{w}", da, {"input": {"ruleId": RULE}}, pid, "w")]
CASES += [("create-rule-self", ca, {"input": {"assignmentId": PR, "assessorIds": [s1], "assesseeIds": [s1]}}, T, "w"),
          ("create-rule-conflict", ca, {"input": {"assignmentId": PR, "assessorIds": [s1], "assesseeIds": [s2], "mustReview": False, "reviewPermitted": False}}, T, "w"),
          ("create-rule-reciprocal", ca, {"input": {"assignmentId": PR, **base, "reciprocal": True}}, T, "w"),
          ("create-rule-many", ca, {"input": {"assignmentId": PR, "assessorIds": [s1, s2], "assesseeIds": [s1, s2]}}, T, "w"),
          ("create-rule-outsider-user", ca, {"input": {"assignmentId": PR, "assessorIds": [str(S["admin_id"])], "assesseeIds": [s1]}}, T, "w"),
          ("create-rule-nonpr", ca, {"input": {"assignmentId": str(S["assignment"]), **base}}, T, "w"),
          ("create-rule-garbage", ca, {"input": {"assignmentId": "x!", **base}}, T, "w"),
          ("create-rule-empty-ids", ca, {"input": {"assignmentId": PR, "assessorIds": [], "assesseeIds": []}}, T, "w"),
          ("update-rule-missing", ua, {"input": {"ruleId": "999999", **base}}, T, "w"),
          ("delete-rule-missing", da, {"input": {"ruleId": "999999"}}, T, "w"),
          ("delete-rule-relay", da, {"input": {"ruleId": rel("AllocationRule", RULE)}}, T, "w")]
CASES += empties(["GetPeerReviewAssignment", "GetReviewerSubmission", "CreateAllocationRule", "GetCourseModulesForPeerReviews"])
