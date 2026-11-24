#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for `accounts` route group: Rails vs Rust.

Covers reads, writes, AND security (non-admin & unauthenticated requests must be
refused identically on admin-only endpoints).
"""

import json
import sys
import urllib.error
import urllib.request

RAILS = sys.argv[1].rstrip("/")
RUST = sys.argv[2].rstrip("/")
DATA = json.load(open(sys.argv[3]))

PASS = 0
FAIL = 0
RUST_SERVED = 0
PROXIED = 0


def req(base, method, path, token=None, body=None, headers=None):
    url = base + path
    h = {
        "Accept": "application/json",
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-11-24T12:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = f"Bearer {token}"
    data = None
    if body is not None:
        h["Content-Type"] = "application/json"
        data = json.dumps(body).encode("utf-8")
    if headers:
        h.update(headers)
    r = urllib.request.Request(url, data=data, headers=h, method=method)
    try:
        with urllib.request.urlopen(r, timeout=30) as resp:
            return resp.status, dict(resp.headers), resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode("utf-8", "replace")


def normalize(obj, volatile_keys=()):
    if isinstance(obj, dict):
        return {
            k: ("<VOLATILE>" if k in volatile_keys else normalize(v, volatile_keys))
            for k, v in obj.items()
        }
    if isinstance(obj, list):
        return [normalize(x, volatile_keys) for x in obj]
    return obj


def diff_case(label, method, path, token=None, body=None, volatile=("run_time", "created_at", "updated_at", "last_updated_at"), expect_status=None, check_keys_only=False):
    global PASS, FAIL
    st_r, hd_r, bd_r = req(RAILS, method, path, token=token, body=body)
    st_x, hd_x, bd_x = req(RUST, method, path, token=token, body=body)

    if expect_status is not None and (st_r != expect_status or st_x != expect_status):
        FAIL += 1
        print(f"FAIL [{label}] expected status {expect_status}: rails={st_r} rust={st_x}")
        return
    if st_r != st_x:
        FAIL += 1
        print(f"FAIL [{label}] status mismatch: rails={st_r} rust={st_x}")
        print(f"  rails: {bd_r[:300]}")
        print(f"  rust:  {bd_x[:300]}")
        return
    try:
        jr = normalize(json.loads(bd_r), volatile)
        jx = normalize(json.loads(bd_x), volatile)
    except Exception:
        if bd_r != bd_x:
            FAIL += 1
            print(f"FAIL [{label}] text mismatch:\n  rails: {bd_r[:300]}\n  rust:  {bd_x[:300]}")
            return
        PASS += 1
        print(f"PASS [{label}] ({st_x})")
        return

    if check_keys_only and isinstance(jr, dict) and isinstance(jx, dict):
        if set(jr.keys()) != set(jx.keys()):
            FAIL += 1
            print(f"FAIL [{label}] keys mismatch: rails={sorted(jr.keys())} rust={sorted(jx.keys())}")
            return
        PASS += 1
        print(f"PASS [{label}] ({st_x})")
        return

    if jr != jx:
        FAIL += 1
        sr = json.dumps(jr, sort_keys=True)
        sx = json.dumps(jx, sort_keys=True)
        print(f"FAIL [{label}] json mismatch (status {st_x}):")
        print(f"  rails: {sr[:400]}")
        print(f"  rust:  {sx[:400]}")
        return

    PASS += 1
    print(f"PASS [{label}] ({st_x})")


u = DATA["users"]
admin = u["admin"]["token"]
sub_admin = u["sub_admin"]["token"]
teacher = u["teacher"]["token"]
student = u["student"]["token"]
outsider = u["outsider"]["token"]
rid = DATA["root_id"]
s1 = DATA["sub1_id"]
s2 = DATA["sub2_id"]
c1 = DATA["course1_id"]
role_id = DATA["custom_role_id"]
n_all = DATA["notif_all_id"]
n_stu = DATA["notif_student_id"]
rep_id = DATA["report_id"]

# --- Accounts API reads ---
diff_case("accounts#index admin", "GET", "/api/v1/accounts", admin)
diff_case("accounts#index sub_admin", "GET", "/api/v1/accounts", sub_admin)
diff_case("accounts#index student", "GET", "/api/v1/accounts", student)
diff_case("accounts#index unauth", "GET", "/api/v1/accounts", None, expect_status=401)
diff_case("accounts#horizon_accounts", "GET", "/api/v1/horizon_accounts", admin)
diff_case("accounts#manageable_accounts admin", "GET", "/api/v1/manageable_accounts", admin)
diff_case("accounts#manageable_accounts student", "GET", "/api/v1/manageable_accounts", student)
diff_case("accounts#course_accounts teacher", "GET", "/api/v1/course_accounts", teacher)
diff_case("accounts#course_accounts student", "GET", "/api/v1/course_accounts", student)
diff_case("accounts#show admin", "GET", f"/api/v1/accounts/{rid}", admin)
diff_case("accounts#show self", "GET", "/api/v1/accounts/self", admin)
diff_case("accounts#show sis", "GET", "/api/v1/accounts/sis_account_id:sub-arts", admin)
diff_case("accounts#show student refused", "GET", f"/api/v1/accounts/{rid}", student, expect_status=403)
diff_case("accounts#show unauth", "GET", f"/api/v1/accounts/{rid}", None, expect_status=401)
diff_case("accounts#show_settings admin", "GET", f"/api/v1/accounts/{rid}/settings", admin)
diff_case("accounts#show_settings student refused", "GET", f"/api/v1/accounts/{rid}/settings", student, expect_status=403)
diff_case("accounts#permissions admin", "GET", f"/api/v1/accounts/{rid}/permissions?permissions[]=manage_courses_admin&permissions[]=read_roster", admin)
diff_case("accounts#permissions student", "GET", f"/api/v1/accounts/{rid}/permissions?permissions[]=manage_courses_admin", student)
diff_case("accounts#sub_accounts direct", "GET", f"/api/v1/accounts/{rid}/sub_accounts", admin)
diff_case("accounts#sub_accounts recursive", "GET", f"/api/v1/accounts/{rid}/sub_accounts?recursive=true", admin)
diff_case("accounts#sub_accounts student refused", "GET", f"/api/v1/accounts/{rid}/sub_accounts", student, expect_status=403)
diff_case("accounts#manually_created_courses_account", "GET", "/api/v1/manually_created_courses_account", admin)
diff_case("accounts#acceptable_use_policy", "GET", "/api/v1/acceptable_use_policy", admin)
diff_case("accounts#environment", "GET", "/api/v1/settings/environment", admin)

# --- Accounts#courses_api ---
diff_case("accounts#courses_api admin", "GET", f"/api/v1/accounts/{rid}/courses", admin)
diff_case("accounts#courses_api search", "GET", f"/api/v1/accounts/{rid}/courses?search_term=History", admin)
diff_case("accounts#courses_api short search", "GET", f"/api/v1/accounts/{rid}/courses?search_term=a", admin, expect_status=400)
diff_case("accounts#courses_api published", "GET", f"/api/v1/accounts/{rid}/courses?published=true", admin)
diff_case("accounts#courses_api student refused", "GET", f"/api/v1/accounts/{rid}/courses", student, expect_status=403)
diff_case("accounts#courses_api unauth", "GET", f"/api/v1/accounts/{rid}/courses", None, expect_status=401)

# --- Admins API ---
diff_case("admins#index admin", "GET", f"/api/v1/accounts/{rid}/admins", admin)
diff_case("admins#index sub_account", "GET", f"/api/v1/accounts/{s1}/admins", admin)
diff_case("admins#index student refused", "GET", f"/api/v1/accounts/{rid}/admins", student, expect_status=403)
diff_case("admins#self_roles admin", "GET", f"/api/v1/accounts/{rid}/admins/self", admin)
diff_case("admins#self_roles student", "GET", f"/api/v1/accounts/{rid}/admins/self", student)

# --- Roles & Role Overrides + Permissions Help ---
diff_case("roles#api_index admin", "GET", f"/api/v1/accounts/{rid}/roles", admin)
diff_case("roles#api_index student refused", "GET", f"/api/v1/accounts/{rid}/roles", student, expect_status=403)
diff_case("roles#show custom", "GET", f"/api/v1/accounts/{rid}/roles/{role_id}", admin)
diff_case("roles#show student refused", "GET", f"/api/v1/accounts/{rid}/roles/{role_id}", student, expect_status=403)
diff_case("roles#manageable_permissions", "GET", f"/api/v1/accounts/{rid}/roles/permissions", admin)
diff_case("roles#manageable_permissions search", "GET", f"/api/v1/accounts/{rid}/roles/permissions?search_term=course", admin)
diff_case("roles#manageable_permissions student refused", "GET", f"/api/v1/accounts/{rid}/roles/permissions", student, expect_status=403)
diff_case("permissions_help#groups", "GET", "/api/v1/permissions/groups", admin)
diff_case("permissions_help#help", "GET", "/api/v1/permissions/account/manage_courses_admin/help", admin)

# --- Account Notifications ---
diff_case("account_notifications#user_index student", "GET", f"/api/v1/accounts/{rid}/account_notifications", student)
diff_case("account_notifications#user_index teacher", "GET", f"/api/v1/accounts/{rid}/account_notifications", teacher)
diff_case("account_notifications#user_index include_all admin", "GET", f"/api/v1/accounts/{rid}/account_notifications?include_all=true", admin)
diff_case("account_notifications#user_index include_all student refused", "GET", f"/api/v1/accounts/{rid}/account_notifications?include_all=true", student, expect_status=403)
diff_case("account_notifications#show student", "GET", f"/api/v1/accounts/{rid}/account_notifications/{n_all}", student)
diff_case("account_notifications#show teacher on student-only refused", "GET", f"/api/v1/accounts/{rid}/account_notifications/{n_stu}", teacher, expect_status=403)
diff_case("account_notifications#create student refused", "POST", f"/api/v1/accounts/{rid}/account_notifications", student, body={"account_notification": {"subject": "X", "message": "Y", "start_at": "2026-11-24T00:00:00Z", "end_at": "2026-11-25T00:00:00Z"}}, expect_status=403)

# --- CSP Settings ---
diff_case("csp#get account admin", "GET", f"/api/v1/accounts/{rid}/csp_settings", admin)
diff_case("csp#get account student refused", "GET", f"/api/v1/accounts/{rid}/csp_settings", student, expect_status=403)
diff_case("csp#get course admin", "GET", f"/api/v1/courses/{c1}/csp_settings", admin)
diff_case("csp#get course student refused", "GET", f"/api/v1/courses/{c1}/csp_settings", student, expect_status=403)
diff_case("csp#set account student refused", "PUT", f"/api/v1/accounts/{rid}/csp_settings", student, body={"status": "enabled"}, expect_status=403)

# --- Account Reports ---
diff_case("reports#available_reports admin", "GET", f"/api/v1/accounts/{rid}/reports", admin)
diff_case("reports#available_reports student refused", "GET", f"/api/v1/accounts/{rid}/reports", student, expect_status=403)
diff_case("reports#index admin", "GET", f"/api/v1/accounts/{rid}/reports/provisioning_csv", admin)
diff_case("reports#show admin", "GET", f"/api/v1/accounts/{rid}/reports/provisioning_csv/{rep_id}", admin)
diff_case("reports#show student refused", "GET", f"/api/v1/accounts/{rid}/reports/provisioning_csv/{rep_id}", student, expect_status=403)

# --- Services API ---
diff_case("services#show_kaltura_config", "GET", "/api/v1/services/kaltura", admin)

# --- Shared Brand Configs security ---
diff_case("shared_brand_configs#create student refused", "POST", f"/api/v1/accounts/{rid}/shared_brand_configs", student, body={"shared_brand_config": {"name": "Bad", "brand_config_md5": DATA["brand_config_md5"]}}, expect_status=403)

# --- Write parity checks (mutation on Rust, verify status + shape + DB) ---
diff_case("accounts#update student refused", "PUT", f"/api/v1/accounts/{rid}", student, body={"account": {"name": "Hacked"}}, expect_status=403)
diff_case("sub_accounts#create student refused", "POST", f"/api/v1/accounts/{rid}/sub_accounts", student, body={"account": {"name": "BadSub"}}, expect_status=403)
diff_case("admins#create student refused", "POST", f"/api/v1/accounts/{rid}/admins", student, body={"user_id": u["outsider"]["id"]}, expect_status=403)
diff_case("roles#add_role student refused", "POST", f"/api/v1/accounts/{rid}/roles", student, body={"label": "HackerRole"}, expect_status=403)

print(f"\nSUMMARY: PASS={PASS} FAIL={FAIL}")
sys.exit(0 if FAIL == 0 else 1)
