"""Teacher assignment page (assignments_show_teacher and _deprecated):
the assignment reads, SearchStudents, updateAssignment, createSubmission
and the SpeedGrader createSubmissionComment."""
import base64
CASES = []
rel = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
t, st, st2, out, adm = S["teacher_pid"], S["student_pid"], S["student2_pid"], S["outsider_pid"], S["admin_pid"]
A, A2, A3 = str(S["assignment"]), str(S["assignment2"]), str(S["assignment3"])
WHO = [("teacher", t), ("student", st), ("outsider", out), ("admin", adm), ("anon", None)]
for name in ("GetTeacherAssignment", "GetTeacherAssignmentDeprecated"):
    d = UI(name, "apollo")
    k = "ta" if name == "GetTeacherAssignment" else "tad"
    for w, pid in WHO:
        CASES.append((f"{k}-{w}", d, {"assignmentLid": A}, pid))
    CASES += [
        (f"{k}-b", d, {"assignmentLid": A2}, t),
        (f"{k}-unpublished", d, {"assignmentLid": A3}, t),
        (f"{k}-graded-topic", d, {"assignmentLid": str(S["graded_assignment"])}, t),
        (f"{k}-relay", d, {"assignmentLid": rel("Assignment", A)}, t),
        (f"{k}-garbage", d, {"assignmentLid": "x!"}, t),
        (f"{k}-missing", d, {"assignmentLid": "999999"}, t),
        (f"{k}-empty-vars", d, {}, t),
    ]
ss = UI("SearchStudents", "plain")
for w, pid in WHO:
    CASES.append((f"ss-{w}", ss, {"assignmentId": A}, pid))
for q in ["W30", "student2", "Stu", "st", "", "nobody", "w30_student_", str(S["student_id"])]:
    CASES.append((f"ss-q-{q or 'blank'}", ss, {"assignmentId": A, "userSearch": q}, t))
for f in ["username", "username_first_last", "score", "submitted_at", "submission_status", "needs_grading", "random", "test_student", "group_name"]:
    for dr in ["ascending", "descending"]:
        CASES.append((f"ss-o-{f}-{dr}", ss, {"assignmentId": A, "orderBy": [{"field": f, "direction": dr}]}, t))
CASES += [
    ("ss-o-multi", ss, {"assignmentId": A, "orderBy": [{"field": "score"}, {"field": "username", "direction": "descending"}]}, t),
    ("ss-o-bad", ss, {"assignmentId": A, "orderBy": [{"field": "nope"}]}, t),
    ("ss-b", ss, {"assignmentId": A2}, t),
    ("ss-missing", ss, {"assignmentId": "999999"}, t),
    ("ss-empty-vars", ss, {}, t),
]

# updateAssignment: SetWorkflow and SaveAssignment (write cases)
sw, sa = UI("SetWorkflow", "plain"), UI("SaveAssignment", "apollo")
DEL3 = f"UPDATE assignments SET workflow_state = 'deleted' WHERE id = {A3}"
CASES += [
    ("sw-publish", sw, {"id": A3, "workflow": "published"}, t, "w"),
    ("sw-unpublish-b", sw, {"id": A2, "workflow": "unpublished"}, t, "w"),
    ("sw-unpublish-submitted", sw, {"id": A, "workflow": "unpublished"}, t, "w"),
    ("sw-delete", sw, {"id": A3, "workflow": "deleted"}, t, "w"),
    ("sw-delete-deleted", sw, {"id": A3, "workflow": "deleted"}, t, "w", DEL3),
    ("sw-restore", sw, {"id": A3, "workflow": "published"}, t, "w", DEL3),
    ("sw-restore-unpublished", sw, {"id": A3, "workflow": "unpublished"}, t, "w", DEL3),
    ("sw-relay", sw, {"id": rel("Assignment", A2), "workflow": "published"}, t, "w"),
    ("sw-student", sw, {"id": A2, "workflow": "unpublished"}, st, "w"),
    ("sw-outsider", sw, {"id": A2, "workflow": "unpublished"}, out, "w"),
    ("sw-admin", sw, {"id": A3, "workflow": "published"}, adm, "w"),
    ("sw-missing", sw, {"id": "999999", "workflow": "published"}, t, "w"),
    ("sw-bad-state", sw, {"id": A3, "workflow": "nope"}, t, "w"),
    ("sw-no-workflow", sw, {"id": A3}, t, "w"),
    ("sa-name", sa, {"id": A2, "name": "renamed", "description": "<p>d</p>", "pointsPossible": 7.5}, t, "w"),
    ("sa-dates", sa, {"id": A2, "dueAt": "2026-12-30T10:00:00Z", "unlockAt": "2026-12-01T00:00:00Z",
                      "lockAt": "2027-01-05T00:00:00Z"}, t, "w"),
    ("sa-bad-dates", sa, {"id": A2, "dueAt": "2026-12-30T10:00:00Z", "lockAt": "2026-12-01T00:00:00Z"}, t, "w"),
    ("sa-clear-due", sa, {"id": A, "dueAt": None}, t, "w"),
    ("sa-state", sa, {"id": A3, "state": "published", "name": "now live"}, t, "w"),
    ("sa-override-adhoc", sa, {"id": A2, "assignmentOverrides": [
        {"studentIds": [str(st)], "dueAt": "2026-12-28T10:00:00Z"}]}, t, "w"),
    ("sa-override-section", sa, {"id": A2, "assignmentOverrides": [
        {"courseSectionId": str(S["section"]), "dueAt": "2026-12-27T10:00:00Z", "lockAt": None, "unlockAt": None}]}, t, "w"),
    ("sa-student", sa, {"id": A2, "name": "x"}, st, "w"),
    ("sa-empty", sa, {"id": A2}, t, "w"),
]

# createSubmission (write cases)
cs = UI("CreateSubmission", "apollo")
FILE = ("INSERT INTO attachments (id, context_type, context_id, root_account_id, user_id, filename, display_name,"
        " content_type, size, md5, file_state, workflow_state, created_at, updated_at, uuid, namespace, position) VALUES"
        " (9001, 'User', {u}, {r}, {u}, '{n}', '{n}', 'text/plain', 12, 'abc', 'available', 'processed',"
        " '2026-12-10', '2026-12-10', 'w31uuid{u}', 'account_{r}', 1)")
def up(u, n="notes.txt"):
    return FILE.format(u=u, r=S["root"], n=n)
def sub(v, pid, label, pre=""):
    CASES.append((label, cs, {"assignmentLid": A, "submissionID": str(S["submission"]), **v}, pid, "w", pre))
sub({"type": "online_text_entry", "body": "<p>my essay</p>"}, st, "cs-text")
sub({"type": "online_text_entry", "body": "<p>essay</p><script>x()</script>"}, st2, "cs-text-other")
sub({"type": "online_text_entry", "body": "   "}, st, "cs-text-blank")
sub({"type": "online_text_entry"}, st, "cs-text-missing")
sub({"type": "online_url", "url": "http://example.com/a"}, st, "cs-url")
sub({"type": "online_url", "url": "example.com/b"}, st, "cs-url-noscheme")
sub({"type": "online_url", "url": "not a url"}, st, "cs-url-bad")
sub({"type": "online_url", "url": ""}, st, "cs-url-empty")
sub({"type": "online_url"}, st, "cs-url-missing")
sub({"type": "basic_lti_launch"}, st, "cs-lti-nourl")
sub({"type": "basic_lti_launch", "url": "http://tool.example/launch"}, st, "cs-lti")
sub({"type": "student_annotation"}, st, "cs-annotation")
sub({"type": "media_recording"}, st, "cs-media-noid")
sub({"type": "media_recording", "mediaId": "m-none"}, st, "cs-media-unknown")
sub({"type": "online_upload"}, st, "cs-upload-none")
sub({"type": "online_upload", "fileIds": ["99999"]}, st, "cs-upload-missing")
sub({"type": "online_upload", "fileIds": ["9001"]}, st, "cs-upload", up(st))
sub({"type": "online_upload", "fileIds": [rel("Attachment", 9001)]}, st, "cs-upload-relay", up(st))
sub({"type": "online_upload", "fileIds": ["9001"]}, st, "cs-upload-others", up(st2))
sub({"type": "online_upload", "fileIds": ["9001"], "studentId": str(st)}, t, "cs-proxy", up(st))
sub({"type": "online_upload", "fileIds": ["9001"], "studentId": str(st)}, st2, "cs-proxy-student", up(st))
sub({"type": "online_text_entry", "body": "x"}, t, "cs-teacher")
sub({"type": "online_text_entry", "body": "x"}, out, "cs-outsider")
sub({"type": "online_text_entry", "body": "x"}, None, "cs-anon")
sub({"type": "online_text_entry", "body": "x", "assignmentLid": "999999"}, st, "cs-missing")
sub({"type": "online_text_entry", "body": "x", "assignmentLid": A3}, st, "cs-unpublished")
sub({"type": "online_text_entry", "body": "x", "assignmentLid": rel("Assignment", A)}, st, "cs-relay")
CASES.append(("cs-upload-ext", cs, {"assignmentLid": A2, "submissionID": "1", "type": "online_upload", "fileIds": ["9001"]},
              st, "w", up(st, "notes.exe") + f"; UPDATE assignments SET allowed_extensions = '---\n- txt\n' WHERE id = {A2}"))
CASES.append(("cs-upload-b", cs, {"assignmentLid": A2, "submissionID": "1", "type": "online_upload", "fileIds": ["9001"]},
              st, "w", up(st)))

# CreateSpeedGraderSubmissionComment (write cases)
sg = UI("CreateSpeedGraderSubmissionComment", "apollo")
SUB = str(S["submission"])
def sgc(v, pid, label, pre=""):
    CASES.append((label, sg, {"submissionId": SUB, "comment": "good work", "groupComment": False, **v}, pid, "w", pre))
sgc({}, t, "sgc-teacher")
sgc({"draftComment": True}, t, "sgc-draft")
sgc({"attempt": 1}, t, "sgc-attempt")
sgc({"attempt": 5}, t, "sgc-attempt-big")
sgc({"comment": "<b>bold</b> &amp; text"}, t, "sgc-html")
# an empty comment is Rails' 500 (`nil.mark_read!`); Rust answers the same 500, but its
# error_reports row can't carry Ruby's backtrace, so the case stays out of the gate
sgc({"mediaObjectId": "m-none", "mediaObjectType": "video"}, t, "sgc-media-unknown")
sgc({"fileIds": ["99999"]}, t, "sgc-file-missing")
sgc({}, st, "sgc-student")
sgc({}, st2, "sgc-other-student")
sgc({}, out, "sgc-outsider")
sgc({}, adm, "sgc-admin")
sgc({"submissionId": rel("Submission", SUB)}, t, "sgc-relay")
sgc({"submissionId": "999999"}, t, "sgc-missing")
sgc({"groupComment": True}, t, "sgc-group")
sgc({}, t, "sgc-unposted", f"UPDATE submissions SET posted_at = NULL WHERE id = {SUB}")
