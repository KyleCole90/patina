#!/usr/bin/env python3
"""Gate 1 HTTP parity for courses#create and course_json syllabus_body."""
import json, sys, urllib.error, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
U = setup["users"]

def call(base, method, path, who, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req, timeout=30)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

def norm(obj):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("id", "uuid", "created_at"):
                out[k] = f"<{k}>"
            elif k == "calendar" and isinstance(v, dict) and "ics" in v:
                out[k] = {"ics": "<ics>"}
            elif k == "sis_course_id" and isinstance(v, str) and v.startswith("SIS-"):
                out[k] = "<sis>"
            else:
                out[k] = norm(v)
        return out
    if isinstance(obj, list):
        return [norm(x) for x in obj]
    return obj

root = setup["root_id"]
term = setup["term_id"]
cases = [
    ("full_create_with_end_at", "POST", f"/api/v1/accounts/{root}/courses", "admin",
     {"offer": True, "course": {
         "name": "Test Course", "course_code": "TC101",
         "start_at": "2011-01-01T00:00:00-0700", "end_at": "2011-05-01T00:00:00-0700",
         "is_public": True, "is_public_to_auth_users": False, "public_syllabus": True,
         "allow_wiki_comments": True, "allow_student_forum_attachments": True,
         "open_enrollment": True, "term_id": term, "self_enrollment": True,
         "restrict_enrollments_to_course_dates": True, "hide_final_grades": True,
         "apply_assignment_group_weights": True, "public_description": "Desc",
         "course_format": "online", "time_zone": "America/Juneau", "license": "cc_by_sa",
         "template": False,
     }}, None),
    ("default_create_conclude_at", "POST", f"/api/v1/accounts/{root}/courses", "admin",
     {"course": {"name": "Biology 101 Intro"}}, None),
    ("enroll_me_create", "POST", f"/api/v1/accounts/{root}/courses", "admin",
     {"enroll_me": "true", "course": {"name": "Enrolled Course"}}, None),
    ("limited_admin_strips_quota_and_vis", "POST", f"/api/v1/accounts/{root}/courses", "limited",
     {"course": {"name": "Limited Course", "storage_quota_mb": 9999, "is_public": True, "public_syllabus": True}}, None),
    ("subaccount_create", "POST", f"/api/v1/accounts/{root}/courses", "admin",
     {"course": {"name": "Sub Course", "account_id": setup["sub_id"]}}, None),
    ("duplicate_sis_400", "POST", f"/api/v1/accounts/{root}/courses", "admin",
     {"course": {"name": "Dup", "sis_course_id": "SIS-TAKEN"}}, None),
    ("invalid_dates_400", "POST", f"/api/v1/accounts/{root}/courses", "admin",
     {"course": {"name": "Bad Dates", "restrict_enrollments_to_course_dates": True,
                 "start_at": "2026-05-01T00:00:00Z", "end_at": "2026-01-01T00:00:00Z"}}, None),
    ("sis_reactivation", "POST", f"/api/v1/accounts/{root}/courses", "admin",
     {"enable_sis_reactivation": "1", "course": {"name": "Ignored", "sis_course_id": "SIS-REACT-RAILS"}},
     {"enable_sis_reactivation": "1", "course": {"name": "Ignored", "sis_course_id": "SIS-REACT-RUST"}}),
    ("k5_homeroom_sync", "POST", f"/api/v1/accounts/{setup['k5_acct_id']}/courses", "admin",
     {"enroll_me": "true", "course": {"name": "Math K5", "sync_enrollments_from_homeroom": True,
                                      "homeroom_course_id": setup["homeroom_id"]}}, None),
    ("template_copy", "POST", f"/api/v1/accounts/{setup['tpl_acct_id']}/courses", "admin",
     {"offer": True, "course": {"name": "From Template"}}, None),
    ("refused_student", "POST", f"/api/v1/accounts/{root}/courses", "student",
     {"course": {"name": "Nope"}}, None),
    ("refused_anon", "POST", f"/api/v1/accounts/{root}/courses", None,
     {"course": {"name": "Nope"}}, None),
    ("get_syllabus_body", "GET", f"/api/v1/courses/{setup['existing_id']}?include[]=syllabus_body", "admin",
     None, None),
]

ok = 0
for name, method, path, who, b_rails, b_rust in cases:
    if b_rust is None:
        b_rust = b_rails
    st1, body1 = call(rails_url, method, path, who, b_rails)
    st2, body2 = call(rust_url, method, path, who, b_rust)
    try:
        j1, j2 = norm(json.loads(body1)), norm(json.loads(body2))
    except Exception:
        j1, j2 = body1, body2
    if st1 == st2 and j1 == j2:
        print(f"PASS {name} ({st1})")
        ok += 1
    else:
        print(f"FAIL {name}: rails={st1} rust={st2}")
        if j1 != j2:
            print("  RAILS:", json.dumps(j1, sort_keys=True)[:600])
            print("  RUST :", json.dumps(j2, sort_keys=True)[:600])

print(f"\n{ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
