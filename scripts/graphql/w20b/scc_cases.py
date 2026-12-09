import base64
def relay(t, i): return base64.b64encode(f"{t}-{i}".encode()).decode()
c, s, t, st = S["course"], S["student_id"], S["teacher_pid"], S["student_pid"]
F = "ops_reads.rs"; D = "DOC_STUDENT_CONTEXT_CARD"
sids = {"legacy": str(s), "relayUser": relay("User", s), "relayCourse": relay("Course", s), "padded": "00" + str(s), "abc": "abc", "empty": "", "nonb64": "!!!", "missing": "999999999", "neg": "-1", "float": "1.5", "teacher": str(S["teacher_id"]), "outsider": str(S["teacher_id"]+2)}
cids = {"legacy": str(c), "relayCourse": relay("Course", c), "relayUser": relay("User", c), "padded": "0" + str(c), "abc": "abc", "missing": "999999999", "empty": ""}
CASES = []
for k, v in sids.items():
    for who, pid in (("teacher", t), ("student", st)):
        CASES.append((f"sid-{k}-{who}", F, D, {"courseId": str(c), "studentId": v}, pid))
for k, v in cids.items():
    CASES.append((f"cid-{k}", F, D, {"courseId": v, "studentId": str(s)}, t))
CASES.append(("outsider", F, D, {"courseId": str(c), "studentId": str(s)}, S["outsider_pid"]))
CASES.append(("loggedout", F, D, {"courseId": str(c), "studentId": str(s)}, None))
for k, v in {"nonb64": "!!!", "neg": "-1"}.items():
    CASES.append((f"cid-{k}", F, D, {"courseId": v, "studentId": str(s)}, t))
# section-limited TA: own-section student s2 and other-section student
CASES.append(("ta-s2", F, D, {"courseId": str(c), "studentId": str(B["s2_id"])}, B["ta_pid"]))
CASES.append(("ta-s", F, D, {"courseId": str(c), "studentId": str(s)}, B["ta_pid"]))
CASES.append(("obs-s", F, D, {"courseId": str(c), "studentId": str(s)}, B["obs_pid"]))
CASES.append(("obs-s2", F, D, {"courseId": str(c), "studentId": str(B["s2_id"])}, B["obs_pid"]))
# the outsider teaches c2, which the student is in
CASES.append(("outsider-shared-c1", F, D, {"courseId": str(c), "studentId": str(s)}, S["outsider_pid"]))
CASES.append(("outsider-shared-c2", F, D, {"courseId": str(B["c2"]), "studentId": str(s)}, S["outsider_pid"]))
CASES.append(("s2-sees-s", F, D, {"courseId": str(c), "studentId": str(s)}, B["s2_pid"]))
CASES.append(("teacher-tags", F, D, {"courseId": str(c), "studentId": str(s)}, t))
CASES.append(("teacher-tags-s2", F, D, {"courseId": str(c), "studentId": str(B["s2_id"])}, t))
