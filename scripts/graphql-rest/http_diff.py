#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for the wave 6 graphql-rest operations (ops_wave6.rs).

Usage: http_diff.py <rails_url> <rust_url> <setup.json>   (run by http_diff.sh)

Documents: the plain and Apollo (__typename) documents ops_wave6.rs
dispatches on. Each plain document is checked against the gql template
the frontend sends (ui/, found by operation name) whenever that template
has no ${fragment} interpolation; the rest are confirmed by the served=
lines http_diff.sh prints.

Reads go to twin a on both servers. Mutations run twin a on Rails and
twin b on Rust (same fresh state, see setup.rb); dump.rb then compares
the rows they wrote.

Compared: status, Content-Type, JSON body. Normalized, and only these:
- fixture ids: each side's ids are replaced by their setup key, since the
  twins have different ids (relay ids are decoded first);
- an id-named field ("id", "_id", "*Id") holding an id not in setup
  (a row a mutation created): "<new>";
- nothing is reordered: no field here is a list Rails builds without
  ORDER BY in these fixtures (every list has at most one element).
"""

import base64
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
OPS = os.path.join(REPO, "rust/crates/web/src/routes/graphql/ops_wave6.rs")

NOW = time.strftime("%Y-%m-%dT%H:%M:%S.000000Z", time.gmtime())


def load_docs():
    src = open(OPS).read()
    raw = dict(re.findall(r'const (DOC_[A-Z_]+): &str = r#"(.*?)"#;', src, re.S))
    docs = {}
    for k, v in raw.items():
        op = re.search(r"(?:query|mutation) (\w+)", v).group(1)
        variant = "apollo" if k.endswith("_APOLLO") else "plain"
        docs[(op, variant)] = v
    return docs


def norm_doc(s):
    return " ".join(re.sub(r"[\s,]+", " ", s).split())


def check_docs_against_ui(docs):
    bad = []
    for (op, variant), doc in docs.items():
        if variant != "plain":
            continue
        out = subprocess.run(
            ["grep", "-rlE", rf"(query|mutation) {op}\b", os.path.join(REPO, "ui"),
             "--include=*.ts", "--include=*.tsx", "--include=*.js", "--include=*.jsx"],
            capture_output=True, text=True).stdout.split()
        templates = []
        for f in out:
            if "__tests__" in f:
                continue
            for g in re.findall(r"gql`(.*?)`", open(f).read(), re.S):
                if re.search(rf"(query|mutation) {op}\b", g):
                    templates.append(g)
        plain = [g for g in templates if "${" not in g]
        if not templates:
            bad.append(f"{op}: no ui/ template")
        elif plain and not any(norm_doc(g) == norm_doc(doc) for g in plain):
            bad.append(f"{op}: plain doc differs from ui/ template")
        else:
            print(f"DOC   {op}: {'matches ui/ template' if plain else 'ui/ template interpolates fragments'}")
    for b in bad:
        print(f"DOC MISMATCH  {b}")
    return not bad


def post(base, setup_twin, who, op, doc, variables, label):
    headers = {
        "Host": "www.example.com",
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Domain-Root-Account": str(setup_twin["root_account_id"]),
        "X-Canvas-Test-Example": f"gql-w6-parity[{label}]",
    }
    if who is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(setup_twin[who]["pseudonym_id"])
    body = json.dumps({"operationName": op, "query": doc, "variables": variables}).encode()
    req = urllib.request.Request(f"{base}/api/graphql", data=body, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            status, ctype, raw = resp.status, resp.headers.get("Content-Type"), resp.read()
    except urllib.error.HTTPError as e:
        status, ctype, raw = e.code, e.headers.get("Content-Type"), e.read()
    text = raw.decode("utf-8", errors="replace")
    try:
        parsed = json.loads(text)
    except ValueError:
        parsed = text
    return status, ctype, parsed


def names_for(twin):
    m = {}
    for k, v in twin.items():
        if isinstance(v, dict):
            for kk, vv in v.items():
                m.setdefault(str(vv), []).append(f"{k}.{kk}")
        elif isinstance(v, list):
            for i, vv in enumerate(v):
                m.setdefault(str(vv), []).append(f"{k}[{i}]")
        elif isinstance(v, int):
            m.setdefault(str(v), []).append(k)
    return m


# Small tables (comment bank items, statuses, rubrics) share id values, so
# an id resolves to the setup key whose table matches the enclosing field.
HINTS = {"submissioncomment": "submission_comment_row", "commentbank": "bank_", "gradestatus": "status_", "rubric": "rubric", "enrollment": "enrollment",
         "submission": "submission", "course": "course", "user": "user_id", "discussion": "announcement"}


def name_of(num, names, parent):
    keys = names.get(num)
    if not keys:
        return "<new>"
    hint = next((h for p, h in HINTS.items() if p in (parent or "").lower()), None)
    if hint:
        keys = [k for k in keys if hint in k]
        if not keys:
            return "<new>"
    return "<" + "|".join(sorted(keys)) + ">"


def is_id_key(key):
    return key in ("id", "_id") or key.endswith("Id") or key.endswith("_id")


def normalize(v, names, key=None, parent=None):
    if isinstance(v, dict):
        return {k: normalize(x, names, k, key) for k, x in v.items()}
    if isinstance(v, list):
        return [normalize(x, names, key, parent) for x in v]
    if key and is_id_key(key) and isinstance(v, (int, str)) and not isinstance(v, bool):
        s = str(v)
        if s.isdigit():
            return name_of(s, names, key if key not in ("id", "_id") else parent)
        try:
            dec = base64.b64decode(s + "==").decode()
        except Exception:
            return v
        typ, _, num = dec.partition("-")
        if num.isdigit():
            return f"{typ}-{name_of(num, names, typ)}"
    return v


def main():
    rails, rust, setup_path = sys.argv[1:4]
    s = json.load(open(setup_path))
    A, B = s["a"], s["b"]
    docs = load_docs()
    docs_ok = check_docs_against_ui(docs)
    names_a, names_b = names_for(A), names_for(B)

    # (label, op, variant, who, vars_fn(twin), mutation)
    def read(label, op, who, fn, variants=("plain", "apollo")):
        return [(f"{label} [{v}]", op, v, who, fn, False) for v in variants]

    def mut(label, op, variant, who, fn):
        return [(f"{label} [{variant}]", op, variant, who, fn, True)]

    uid = lambda who: (lambda t: t[who]["user_id"])
    cases = []
    # --- reads
    rg = lambda who, obs=None: (lambda t: {"userId": str(t[who]["user_id"]), "first": 20, "after": None,
                                            "courseFilter": None,
                                            "observedUserId": str(t[obs]["user_id"]) if obs else None})
    cases += read("GetRecentGrades student", "GetRecentGrades", "student", rg("student"))
    cases += read("GetRecentGrades course filter", "GetRecentGrades", "student",
                  lambda t: {**rg("student")(t), "courseFilter": str(t["course_id"])}, ("plain",))
    cases += read("GetRecentGrades observer", "GetRecentGrades", "observer", rg("observer", "student"), ("plain",))
    cases += read("GetRecentGrades other user", "GetRecentGrades", "outsider", rg("student"), ("plain",))
    cases += read("GetRecentGrades unauthenticated", "GetRecentGrades", None, rg("student"), ("plain",))
    sd = lambda t: {"submissionId": str(t["submission_id"])}
    cases += read("GetSubmissionDetails student", "GetSubmissionDetails", "student", sd)
    cases += read("GetSubmissionDetails outsider", "GetSubmissionDetails", "outsider", sd, ("plain",))
    ug = lambda who: (lambda t: {"userID": str(t[who]["user_id"])})
    cases += read("GetUserGroups student", "GetUserGroups", "student", ug("student"))
    cases += read("GetUserGroups other user", "GetUserGroups", "outsider", ug("student"), ("apollo",))
    cases += read("GetUserGroups unauthenticated", "GetUserGroups", None, ug("student"), ("apollo",))
    et = lambda t: {"courseID": str(t["course_id"])}
    cases += read("ExternalTools student", "ExternalTools", "student", et)
    cases += read("ExternalTools outsider", "ExternalTools", "outsider", et, ("apollo",))
    cases += read("ExternalTools unauthenticated", "ExternalTools", None, et, ("apollo",))
    ue = lambda who: (lambda t: {"userId": str(t[who]["user_id"])})
    cases += read("GetUserEnrollments student", "GetUserEnrollments", "student", ue("student"))
    cases += read("GetUserEnrollments other user", "GetUserEnrollments", "outsider", ue("student"), ("apollo",))
    uc = lambda who, scope=None: (lambda t: {"userId": str(t[who]["user_id"]), "first": 5, "scope": scope})
    cases += read("GetUserConversations student", "GetUserConversations", "student", uc("student"))
    cases += read("GetUserConversations unread", "GetUserConversations", "student", uc("student", "unread"), ("plain",))
    cases += read("GetUserConversations other user", "GetUserConversations", "outsider", uc("student"), ("plain",))
    cases += read("GetUserConversations unauthenticated", "GetUserConversations", None, uc("student"), ("plain",))
    ofs = lambda t: {"courseId": str(t["course_id"]), "studentIds": [str(t["student"]["user_id"])], "cursor": None}
    cases += read("ObserversForStudents teacher", "ObserversForStudents", "teacher", ofs)
    cases += read("ObserversForStudents student", "ObserversForStudents", "student", ofs, ("apollo",))
    cases += read("ObserversForStudents outsider", "ObserversForStudents", "outsider", ofs, ("apollo",))

    # --- mutations: refused first (no state change expected), then the writes
    ucs = lambda name, key=None: (lambda t: {"id": str(t[key]) if key else None, "color": "#123456", "name": name})
    cases += mut("UpsertCustomGradingStatus teacher refused", "UpsertCustomGradingStatusMutation", "apollo", "teacher", ucs("Nope"))
    cases += mut("UpsertCustomGradingStatus outsider refused", "UpsertCustomGradingStatusMutation", "apollo", "outsider", ucs("Nope", "status_update_id"))
    cases += mut("UpsertCustomGradingStatus unauthenticated", "UpsertCustomGradingStatusMutation", "apollo", None, ucs("Nope"))
    cases += mut("UpsertCustomGradingStatus create", "UpsertCustomGradingStatusMutation", "apollo", "admin", ucs("Brand New"))
    cases += mut("UpsertCustomGradingStatus update", "UpsertCustomGradingStatusMutation", "plain", "admin", ucs("Renamed", "status_update_id"))
    dcs = lambda t: {"id": str(t["status_delete_id"])}
    cases += mut("DeleteCustomGradingStatus teacher refused", "DeleteCustomGradingStatusMutation", "apollo", "teacher", dcs)
    cases += mut("DeleteCustomGradingStatus admin", "DeleteCustomGradingStatusMutation", "apollo", "admin", dcs)

    cb = lambda t: {"courseId": str(t["course_id"]), "comment": "Great job!"}
    cases += mut("CreateCommentBankItem student refused", "SpeedGraderLegacy_CreateCommentBankItem", "apollo", "student", cb)
    cases += mut("CreateCommentBankItem outsider refused", "SpeedGraderLegacy_CreateCommentBankItem", "apollo", "outsider", cb)
    cases += mut("CreateCommentBankItem unauthenticated", "SpeedGraderLegacy_CreateCommentBankItem", "apollo", None, cb)
    cases += mut("CreateCommentBankItem teacher", "SpeedGraderLegacy_CreateCommentBankItem", "apollo", "teacher", cb)
    cases += mut("UpdateCommentBankItem outsider refused", "SpeedGraderLegacy_UpdateCommentBankItem", "apollo", "outsider",
                 lambda t: {"id": str(t["bank_refused_id"]), "comment": "hijack"})
    cases += mut("UpdateCommentBankItem teacher", "SpeedGraderLegacy_UpdateCommentBankItem", "apollo", "teacher",
                 lambda t: {"id": str(t["bank_update_id"]), "comment": "updated comment"})
    cases += mut("DeleteCommentBankItem student refused", "SpeedGraderLegacy_DeleteCommentBankItem", "apollo", "student",
                 lambda t: {"id": str(t["bank_refused_id"])})
    cases += mut("DeleteCommentBankItem teacher", "SpeedGraderLegacy_DeleteCommentBankItem", "apollo", "teacher",
                 lambda t: {"id": str(t["bank_delete_id"])})

    pp = lambda manual: (lambda t: {"assignmentId": str(t["post_policy_assignment_id"]), "postManually": manual,
                                    "postCommentsAt": None, "postGradesAt": None})
    cases += mut("SetAssignmentPostPolicy student refused", "SetAssignmentPostPolicy", "apollo", "student", pp(True))
    cases += mut("SetAssignmentPostPolicy outsider refused", "SetAssignmentPostPolicy", "apollo", "outsider", pp(True))
    cases += mut("SetAssignmentPostPolicy teacher manual", "SetAssignmentPostPolicy", "apollo", "teacher", pp(True))

    so = lambda key: (lambda t: {"enrollmentId": str(t["student_enrollment_id"]), "gradingPeriodId": None,
                                 "customGradeStatusId": str(t[key]) if key else None})
    cases += mut("SetOverrideStatus student refused", "SetOverrideStatusMutation", "apollo", "student", so("status_update_id"))
    cases += mut("SetOverrideStatus outsider refused", "SetOverrideStatusMutation", "apollo", "outsider", so("status_update_id"))
    cases += mut("SetOverrideStatus teacher set", "SetOverrideStatusMutation", "apollo", "teacher", so("status_update_id"))

    ra = lambda archived: (lambda t: {"id": str(t["rubric_id"]), "archived": archived})
    cases += mut("UpdateRubricArchivedState student refused", "UpdateRubricArchivedState", "plain", "student", ra(True))
    cases += mut("UpdateRubricArchivedState teacher archive", "UpdateRubricArchivedState", "plain", "teacher", ra(True))

    cases += mut("UpdateLearnerDashboardTab unauthenticated", "UpdateLearnerDashboardTabSelection", "plain", None,
                 lambda t: {"tab": "courses"})
    cases += mut("UpdateLearnerDashboardTab courses", "UpdateLearnerDashboardTabSelection", "plain", "student",
                 lambda t: {"tab": "courses"})
    cases += mut("UpdateLearnerDashboardTab dashboard", "UpdateLearnerDashboardTabSelection", "apollo", "student",
                 lambda t: {"tab": "dashboard"})
    layout = json.dumps({"columns": 2, "widgets": [{"id": "course-work-combined-widget", "type": "course_work_combined",
                                                    "position": {"col": 1, "row": 1, "relative": 1}, "title": "Course work"}]})
    cases += mut("UpdateWidgetDashboardLayout student", "UpdateWidgetDashboardLayout", "plain", "student",
                 lambda t: {"layout": layout})

    ar = lambda read: (lambda t: {"discussionTopicId": str(t["announcement_id"]), "read": read})
    cases += mut("UpdateAnnouncementReadState outsider refused", "UpdateAnnouncementReadState", "plain", "outsider", ar(True))
    cases += mut("UpdateAnnouncementReadState student read", "UpdateAnnouncementReadState", "plain", "student", ar(True))

    inv = lambda key: (lambda t: {"enrollmentUuid": t[key]})
    cases += mut("AcceptEnrollmentInvitation other user refused", "AcceptEnrollmentInvitation", "plain", "outsider", inv("invite_refused_uuid"))
    cases += mut("RejectEnrollmentInvitation other user refused", "RejectEnrollmentInvitation", "plain", "student", inv("invite_refused_uuid"))
    cases += mut("AcceptEnrollmentInvitation unknown uuid", "AcceptEnrollmentInvitation", "plain", "invitee",
                 lambda t: {"enrollmentUuid": "no-such-uuid"})
    cases += mut("AcceptEnrollmentInvitation teacher invite", "AcceptEnrollmentInvitation", "plain", "invitee", inv("invite_accept_uuid"))
    cases += mut("AcceptEnrollmentInvitation student invite", "AcceptEnrollmentInvitation", "plain", "invitee", inv("invite_student_accept_uuid"))
    cases += mut("RejectEnrollmentInvitation student invite", "RejectEnrollmentInvitation", "plain", "invitee", inv("invite_reject_uuid"))

    sc = lambda t: {"id": str(t["comment_submission_id"]), "submissionAttempt": t["comment_submission_attempt"],
                    "comment": "Student question", "fileIds": [], "mediaObjectId": None, "mediaObjectType": None,
                    "reviewerSubmissionId": None}
    cases += mut("CreateStudentSubmissionComment outsider refused", "CreateStudentSubmissionComment", "apollo", "outsider", sc)
    cases += mut("CreateStudentSubmissionComment student2 refused", "CreateStudentSubmissionComment", "apollo", "student2", sc)
    cases += mut("CreateStudentSubmissionComment student", "CreateStudentSubmissionComment", "apollo", "student", sc)

    passed = 0
    per_op = {}
    for label, op, variant, who, fn, is_mut in cases:
        doc = docs[(op, variant)]
        ta, tb = (A, B) if is_mut else (A, A)
        r = post(rails, ta, who, op, doc, fn(ta), label)
        u = post(rust, tb, who, op, doc, fn(tb), label)
        nr = (r[0], r[1], normalize(r[2], names_a))
        nu = (u[0], u[1], normalize(u[2], names_b if is_mut else names_a))
        ok = nr == nu
        per_op.setdefault(op, [0, 0])
        per_op[op][1] += 1
        if ok:
            passed += 1
            per_op[op][0] += 1
            print(f"PASS  {label} (status={r[0]})")
        else:
            print(f"FAIL  {label} rails={r[0]} {r[1]} rust={u[0]} {u[1]}")
            print(f"  rails: {json.dumps(nr[2])[:1500]}")
            print(f"  rust:  {json.dumps(nu[2])[:1500]}")

    print()
    for op, (p, n) in per_op.items():
        print(f"OP    {op}: {p}/{n} identical")
    print(f"\nParity: {passed}/{len(cases)} identical; ui/ documents {'ok' if docs_ok else 'MISMATCH'}")
    sys.exit(0 if passed == len(cases) and docs_ok else 1)


if __name__ == "__main__":
    main()
