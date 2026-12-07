import base64
def relay(t, i): return base64.b64encode(f"{t}-{i}".encode()).decode()
st = S["student_id"]
IDS = [("legacy", str(st)), ("padded", "0"+str(st)), ("relay", relay("User", st)), ("wrongtype", relay("Course", st)),
       ("notb64", "a"), ("cast", f"{st}abc"), ("missing", "999999"), ("relaymissing", relay("User", 999999)), ("relayempty", relay("User", "")), ("nl", f"{st}\n")]
CASES = []
for k, v in IDS:
    CASES.append((f"gbstudent {k}", "ops_grading.rs", "DOC_GRADEBOOK_STUDENT", {"courseId": str(S["course"]), "userId": v}, S["teacher_pid"]))
    CASES.append((f"gradesummary {k}", "ops_grading.rs", "DOC_GRADE_SUMMARY_PLAIN", {"courseID": str(S["course"]), "studentId": v}, S["teacher_pid"]))
