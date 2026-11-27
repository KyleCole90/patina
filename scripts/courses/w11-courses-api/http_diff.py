#!/usr/bin/env python3
import json, sys, urllib.error, urllib.request

rails_base, rust_base, setup_path = sys.argv[1:4]
d = json.load(open(setup_path))
root_id = d["root_id"]
c1, c2 = d["c1_id"], d["c2_id"]
tid = d["teacher_id"]

def fetch(base, path, tok):
    hdrs = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if tok:
        hdrs["Authorization"] = f"Bearer {tok}"
    r = urllib.request.Request(f"{base}{path}", headers=hdrs)
    try:
        with urllib.request.urlopen(r, timeout=30) as resp:
            return resp.status, resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

cases = [
    ("acct_a11y_quota_gp_gid", f"/api/v1/accounts/{root_id}/courses?include[]=accessibility_course_statistic&include[]=storage_quota_used_mb&include[]=account_name&include[]=grading_periods&include[]=global_id&per_page=50", d["admin_tok"]),
    ("acct_admin_dashboard_query", f"/api/v1/accounts/{root_id}/courses?include[]=total_students&include[]=active_teachers&include[]=subaccount&include[]=term&include[]=accessibility_course_statistic&teacher_limit=25&per_page=14&no_avatar_fallback=1&page=1&sort=course_name&order=asc", d["admin_tok"]),
    ("acct_by_teachers_sis", f"/api/v1/accounts/{root_id}/courses?by_teachers[]=sis_user_id:w11_t_sis&by_teachers[]={tid}", d["admin_tok"]),
    ("acct_by_teachers_bad", f"/api/v1/accounts/{root_id}/courses?by_teachers[]=bad_id", d["admin_tok"]),
    ("acct_by_subaccounts_sis", f"/api/v1/accounts/{root_id}/courses?by_subaccounts[]=sis_account_id:w11_sub1", d["admin_tok"]),
    ("acct_by_subaccounts_bad", f"/api/v1/accounts/{root_id}/courses?by_subaccounts[]=bad_id", d["admin_tok"]),
    ("acct_refused_student", f"/api/v1/accounts/{root_id}/courses", d["student_tok"]),
    ("show_teacher_all", f"/api/v1/courses/{c1}?include[]=syllabus_versions&include[]=grading_periods&include[]=storage_quota_used_mb&include[]=global_id&include[]=accessibility_course_statistic", d["teacher_tok"]),
    ("show_admin_a11y", f"/api/v1/courses/{c1}?include[]=accessibility_course_statistic&include[]=syllabus_versions&include[]=storage_quota_used_mb", d["admin_tok"]),
    ("show_student_no_sv_no_a11y", f"/api/v1/courses/{c1}?include[]=syllabus_versions&include[]=accessibility_course_statistic&include[]=grading_periods&include[]=global_id", d["student_tok"]),
    ("show_refused_anon", f"/api/v1/courses/{c1}", None),
    ("user_index_includes", "/api/v1/courses?include[]=grading_periods&include[]=storage_quota_used_mb&include[]=global_id&include[]=syllabus_versions", d["teacher_tok"]),
]

diffs = 0
for name, path, tok in cases:
    s1, b1 = fetch(rails_base, path, tok)
    s2, b2 = fetch(rust_base, path, tok)
    try:
        j1, j2 = json.loads(b1), json.loads(b2)
        ok = (s1 == s2) and (j1 == j2)
    except Exception:
        ok = (s1 == s2) and (b1 == b2)
        j1, j2 = b1[:300], b2[:300]
    if ok:
        print(f"PASS {name} ({s1})")
    else:
        diffs += 1
        print(f"FAIL {name}: rails={s1} rust={s2}")
        print("  rails:", json.dumps(j1)[:400])
        print("  rust :", json.dumps(j2)[:400])

sys.exit(1 if diffs else 0)
