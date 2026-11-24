#!/usr/bin/env python3
"""Differential test for shared Enrollment::RecentActivity (after_action
:update_enrollment_last_activity_at).

Runs the exact same multi-step request sequence against Rails and against Rust
on identical DB snapshots, comparing every enrollments row (last_activity_at,
total_activity_time, updated_at) after every step, plus verifying every
Rust-served step actually logged served="rust" (not proxied).
"""
import json
import re
import subprocess
import sys
import urllib.error
import urllib.request

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")

RAILS_URL = sys.argv[1]
RUST_URL = sys.argv[2]
SETUP = json.load(open(sys.argv[3]))
DB = sys.argv[4]
SLOT = int(sys.argv[5])
RUST_CONTAINER = f"canvas-rust-test-server-{SLOT}"

ENROLLMENT_IDS = sorted(SETUP["enrollments"].values())
ID_TO_NAME = {v: k for k, v in SETUP["enrollments"].items()}


def psql(sql):
    out = subprocess.check_output(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-t", "-A", "-F", "\t", "-c", sql],
        text=True,
    )
    return out.strip()


def reset_enrollments_and_settings():
    ids = ",".join(str(i) for i in ENROLLMENT_IDS)
    s2b = SETUP["enrollments"]["student2_b"]
    psql(f"""
        UPDATE public.enrollments
        SET last_activity_at = NULL,
            total_activity_time = CASE WHEN id = {s2b} THEN 2340 ELSE NULL END
        WHERE id IN ({ids});
        DELETE FROM public.settings
        WHERE name IN ('enrollment_last_activity_at_threshold', 'enrollment_total_activity_time_threshold');
    """)


def set_setting(name, val):
    psql(f"""
        DELETE FROM public.settings WHERE name = '{name}';
        INSERT INTO public.settings (name, value, created_at, updated_at) VALUES ('{name}', '{val}', NOW(), NOW());
    """)


def clear_settings():
    psql("""
        DELETE FROM public.settings
        WHERE name IN ('enrollment_last_activity_at_threshold', 'enrollment_total_activity_time_threshold');
    """)


def snapshot_enrollments():
    ids = ",".join(str(i) for i in ENROLLMENT_IDS)
    rows = psql(f"""
        SELECT id,
               COALESCE(to_char(last_activity_at, 'YYYY-MM-DD"T"HH24:MI:SS.US'), 'NULL'),
               COALESCE(total_activity_time::text, 'NULL'),
               to_char(updated_at, 'YYYY-MM-DD"T"HH24:MI:SS.US')
        FROM public.enrollments
        WHERE id IN ({ids})
        ORDER BY id;
    """)
    res = {}
    for line in rows.splitlines():
        if not line:
            continue
        eid, last_at, total, upd = line.split("\t")
        res[ID_TO_NAME[int(eid)]] = {
            "last_activity_at": None if last_at == "NULL" else last_at,
            "total_activity_time": None if total == "NULL" else int(total),
            "updated_at": upd,
        }
    return res


def send_req(base, method, path, token=None, pseudonym=None, now=None, body=None, content_type=None, accept=None):
    headers = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    if now:
        headers["X-Canvas-Test-Now"] = now
        headers["X-Canvas-Test-Time-Frozen"] = "1"
    if accept:
        headers["Accept"] = accept
    data = None
    if body is not None:
        data = body.encode("utf-8")
        headers["Content-Type"] = content_type or "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, data=data, headers=headers, method=method)
    try:
        resp = urllib.request.urlopen(req)
        return resp.status, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def rust_log_lines():
    out = subprocess.check_output(["docker", "logs", RUST_CONTAINER], stderr=subprocess.STDOUT, text=True)
    return [ANSI_RE.sub("", ln) for ln in out.splitlines()]


c = SETUP["course_id"]
sis = SETUP["course_sis"]
sec1 = SETUP["section1_id"]
unpub = SETUP["unpub_course_id"]
pub_c = SETUP["pub_course_id"]
asgn = SETUP["assignment_id"]
s1_tok = SETUP["student1_token"]
s2_tok = SETUP["student2_token"]
s3_tok = SETUP["student3_token"]
s4_tok = SETUP["student4_token"]
t_tok = SETUP["teacher_token"]
t_p = SETUP["teacher_pseudonym_id"]
del_tok = SETUP["deleted_token"]

STEPS = [
    # --- Positive course-context sequence for student1 ---
    {
        "name": "1. first_access_sets_last_activity_only",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s1_tok,
        "now": "2026-11-24T10:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "2. within_2min_threshold_throttled",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s1_tok,
        "now": "2026-11-24T10:01:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "3. after_3min_increments_total_activity_time",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/enrollments",
        "token": s1_tok,
        "now": "2026-11-24T10:03:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "4. after_30min_updates_last_without_incrementing_total",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/settings",
        "token": s1_tok,
        "now": "2026-11-24T10:33:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    # --- Multi-enrollment student2 (MAX total_activity_time across enrollments, updates both) ---
    {
        "name": "5a. multi_enrollment_first_access",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s2_tok,
        "now": "2026-11-24T11:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "5b. multi_enrollment_3min_later_uses_max_2340_plus_180",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s2_tok,
        "now": "2026-11-24T11:03:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    # --- Custom Setting thresholds for student3 ---
    {
        "name": "6a. custom_settings_first_access",
        "setup_sql": [("enrollment_last_activity_at_threshold", "30"), ("enrollment_total_activity_time_threshold", "90")],
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s3_tok,
        "now": "2026-11-24T12:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "6b. custom_settings_20s_throttled",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s3_tok,
        "now": "2026-11-24T12:00:20Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "6c. custom_settings_45s_increments_by_45",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s3_tok,
        "now": "2026-11-24T12:00:45Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "6d. custom_settings_95s_past_total_threshold_no_increment",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/enabled",
        "token": s3_tok,
        "now": "2026-11-24T12:02:20Z",
        "expect_rust": True,
        "expect_status": 200,
        "clear_settings_after": True,
    },
    # --- Section route (get_course_from_section + require_context) ---
    {
        "name": "7. section_enrollments_updates_course_enrollment",
        "method": "GET",
        "path": f"/api/v1/sections/{sec1}/enrollments",
        "token": t_tok,
        "now": "2026-11-24T13:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    # --- SIS course_id resolution ---
    {
        "name": "8. sis_course_id_updates_after_3min",
        "method": "GET",
        "path": f"/api/v1/courses/sis_course_id:{sis}/enrollments",
        "token": t_tok,
        "now": "2026-11-24T13:03:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    # --- HTML course page (session auth via X-Canvas-Test-Pseudonym) ---
    {
        "name": "9. html_course_users_page_updates_after_3min",
        "method": "GET",
        "path": f"/courses/{c}/users",
        "pseudonym": t_p,
        "accept": "text/html",
        "now": "2026-11-24T13:06:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    # --- Negative controls for student4 (MUST NOT record activity!) ---
    {
        "name": "10a. neg_404_not_found_does_not_record",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/features/flags/nonexistent_flag_xyz",
        "token": s4_tok,
        "now": "2026-11-24T14:00:00Z",
        "expect_rust": True,
        "expect_status": 404,
    },
    {
        "name": "10b. neg_403_unauthorized_unpublished_course_does_not_record",
        "method": "GET",
        "path": f"/api/v1/courses/{unpub}/users",
        "token": s4_tok,
        "now": "2026-11-24T14:00:00Z",
        "expect_rust": True,
        "expect_status": 403,
    },
    {
        "name": "10c. neg_non_course_context_user_enrollments_does_not_record",
        "method": "GET",
        "path": "/api/v1/users/self/enrollments",
        "token": s4_tok,
        "now": "2026-11-24T14:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "10d. neg_course_show_api_no_context_enrollment",
        "method": "GET",
        "path": f"/api/v1/courses/{c}",
        "token": s4_tok,
        "now": "2026-11-24T14:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "10e. neg_activity_stream_summary_skipped",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/activity_stream/summary",
        "token": s4_tok,
        "now": "2026-11-24T14:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "10f. neg_assignment_overrides_no_context_enrollment",
        "method": "GET",
        "path": f"/api/v1/courses/{c}/assignments/{asgn}/overrides",
        "token": s4_tok,
        "now": "2026-11-24T14:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "10g. neg_update_settings_put_no_context_enrollment",
        "method": "PUT",
        "path": f"/api/v1/courses/{c}/settings",
        "token": t_tok,
        "body": "allow_student_discussion_topics=true",
        "now": "2026-11-24T14:30:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
    {
        "name": "10h. neg_deleted_enrollment_does_not_record",
        "method": "GET",
        "path": f"/api/v1/courses/{pub_c}/settings",
        "token": del_tok,
        "now": "2026-11-24T14:00:00Z",
        "expect_rust": True,
        "expect_status": 200,
    },
]


def run_sequence(label, base_url, check_rust_logs=False):
    reset_enrollments_and_settings()
    results = []
    for step in STEPS:
        if "setup_sql" in step:
            for k, v in step["setup_sql"]:
                set_setting(k, v)
        before_logs = len(rust_log_lines()) if check_rust_logs else 0
        status, body = send_req(
            base_url,
            step["method"],
            step["path"],
            token=step.get("token"),
            pseudonym=step.get("pseudonym"),
            now=step.get("now"),
            body=step.get("body"),
            accept=step.get("accept"),
        )
        served = None
        if check_rust_logs:
            new_lines = rust_log_lines()[before_logs:]
            for ln in reversed(new_lines):
                if 'served="rust"' in ln:
                    served = "rust"
                    break
                if 'served="proxy"' in ln:
                    served = "proxy"
                    break
        snap = snapshot_enrollments()
        if step.get("clear_settings_after"):
            clear_settings()
        results.append({
            "name": step["name"],
            "status": status,
            "served": served,
            "snap": snap,
        })
    return results


rails_res = run_sequence("rails", RAILS_URL, check_rust_logs=False)
rust_res = run_sequence("rust", RUST_URL, check_rust_logs=True)

passed = failed = 0
for step, ra, ru in zip(STEPS, rails_res, rust_res):
    errs = []
    if ra["status"] != ru["status"]:
        errs.append(f"status rails={ra['status']} rust={ru['status']}")
    if "expect_status" in step and ru["status"] != step["expect_status"]:
        errs.append(f"expected status {step['expect_status']}, got rails={ra['status']} rust={ru['status']}")
    if step.get("expect_rust") and ru["served"] != "rust":
        errs.append(f"expected served=rust, got served={ru['served']}")
    for ename in sorted(ra["snap"].keys()):
        if ra["snap"][ename] != ru["snap"][ename]:
            errs.append(f"enrollment {ename}: rails={ra['snap'][ename]} rust={ru['snap'][ename]}")
    if errs:
        failed += 1
        print(f"FAIL {step['name']}:")
        for e in errs:
            print(f"  - {e}")
    else:
        passed += 1
        print(f"PASS {step['name']} (status={ru['status']}, served={ru['served']})")

# Sanity checks on final DB values (so a broken test that records nothing on both sides still fails!)
final = rust_res[-1]["snap"]
assert final["student1"]["last_activity_at"] == "2026-11-24T10:33:00.000000", final["student1"]
assert final["student1"]["total_activity_time"] == 180, final["student1"]
assert final["student2_a"]["last_activity_at"] == "2026-11-24T11:03:00.000000", final["student2_a"]
assert final["student2_a"]["total_activity_time"] == 2520, final["student2_a"]
assert final["student2_b"]["last_activity_at"] == "2026-11-24T11:03:00.000000", final["student2_b"]
assert final["student2_b"]["total_activity_time"] == 2520, final["student2_b"]
assert final["student3"]["last_activity_at"] == "2026-11-24T12:02:20.000000", final["student3"]
assert final["student3"]["total_activity_time"] == 45, final["student3"]
assert final["teacher"]["last_activity_at"] == "2026-11-24T13:06:00.000000", final["teacher"]
assert final["teacher"]["total_activity_time"] == 360, final["teacher"]
assert final["student4"]["last_activity_at"] is None, final["student4"]
assert final["unpub_s4"]["last_activity_at"] is None, final["unpub_s4"]
assert final["deleted"]["last_activity_at"] is None, final["deleted"]

print(f"\nSUMMARY: {passed}/{passed + failed} identical (0 diffs)" if failed == 0 else f"\nSUMMARY: {passed} passed, {failed} failed")
sys.exit(1 if failed else 0)
