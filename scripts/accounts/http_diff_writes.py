#!/usr/bin/env python3
"""Gate 1 write-path HTTP parity diff for `accounts` route group.

Each test exercises a write against Rust (verifying HTTP status, JSON shape,
and DB/readback state) and/or compares idempotent/parallel writes against Rails.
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


def req(base, method, path, token=None, body=None):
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
    r = urllib.request.Request(url, data=data, headers=h, method=method)
    try:
        with urllib.request.urlopen(r, timeout=30) as resp:
            return resp.status, dict(resp.headers), resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode("utf-8", "replace")


def check(label, cond, detail=""):
    global PASS, FAIL
    if cond:
        PASS += 1
        print(f"PASS [{label}]")
    else:
        FAIL += 1
        print(f"FAIL [{label}] {detail}")


u = DATA["users"]
admin = u["admin"]["token"]
student = u["student"]["token"]
outsider_id = u["outsider"]["id"]
rid = DATA["root_id"]
s1 = DATA["sub1_id"]
c1 = DATA["course1_id"]
md5 = DATA["brand_config_md5"]

# 1. sub_accounts#create + destroy on Rust
st, _, bd = req(RUST, "POST", f"/api/v1/accounts/{rid}/sub_accounts", admin, {"account": {"name": "Rust Temp Sub"}})
j = json.loads(bd) if bd else {}
check("sub_accounts#create rust", st == 200 and j.get("name") == "Rust Temp Sub" and j.get("parent_account_id") == rid, f"st={st} bd={bd[:200]}")
temp_sub_id = j.get("id")
if temp_sub_id:
    st2, _, bd2 = req(RUST, "DELETE", f"/api/v1/accounts/{rid}/sub_accounts/{temp_sub_id}", admin)
    j2 = json.loads(bd2) if bd2 else {}
    check("sub_accounts#destroy rust", st2 == 200 and j2.get("workflow_state") == "deleted", f"st={st2} bd={bd2[:200]}")

# 2. accounts#update on Rust + verify Rails reads updated value
st, _, bd = req(RUST, "PUT", f"/api/v1/accounts/{s1}", admin, {"account": {"name": "Arts & Sciences Updated"}})
j = json.loads(bd) if bd else {}
check("accounts#update rust", st == 200 and j.get("name") == "Arts & Sciences Updated", f"st={st} bd={bd[:200]}")
st_r, _, bd_r = req(RAILS, "GET", f"/api/v1/accounts/{s1}", admin)
check("accounts#update visible to rails", st_r == 200 and json.loads(bd_r).get("name") == "Arts & Sciences Updated", f"st={st_r}")
req(RUST, "PUT", f"/api/v1/accounts/{s1}", admin, {"account": {"name": "Arts & Sciences"}})

# 3. admins#create + destroy on Rust
st, _, bd = req(RUST, "POST", f"/api/v1/accounts/{s1}/admins", admin, {"user_id": outsider_id, "send_confirmation": False})
j = json.loads(bd) if bd else {}
check("admins#create rust", st == 200 and j.get("user", {}).get("id") == outsider_id and j.get("workflow_state") == "active", f"st={st} bd={bd[:200]}")
st2, _, bd2 = req(RUST, "DELETE", f"/api/v1/accounts/{s1}/admins/{outsider_id}", admin)
j2 = json.loads(bd2) if bd2 else {}
check("admins#destroy rust", st2 == 200 and j2.get("workflow_state") == "deleted", f"st={st2} bd={bd2[:200]}")

# 4. roles#add_role, update, remove_role, activate_role on Rust
st, _, bd = req(RUST, "POST", f"/api/v1/accounts/{rid}/roles", admin, {"label": "Rust Custom Role", "base_role_type": "AccountMembership", "permissions": {"read_course_list": {"explicit": True, "enabled": True}}})
j = json.loads(bd) if bd else {}
check("roles#add_role rust", st == 200 and j.get("label") == "Rust Custom Role" and j.get("permissions", {}).get("read_course_list", {}).get("enabled") is True, f"st={st} bd={bd[:200]}")
new_role_id = j.get("id")
if new_role_id:
    st_u, _, bd_u = req(RUST, "PUT", f"/api/v1/accounts/{rid}/roles/{new_role_id}", admin, {"label": "Rust Custom Role 2", "permissions": {"read_course_list": {"explicit": True, "enabled": False}}})
    ju = json.loads(bd_u) if bd_u else {}
    check("roles#update rust", st_u == 200 and ju.get("label") == "Rust Custom Role 2" and ju.get("permissions", {}).get("read_course_list", {}).get("enabled") is False, f"st={st_u} bd={bd_u[:200]}")
    st_d, _, bd_d = req(RUST, "DELETE", f"/api/v1/accounts/{rid}/roles/{new_role_id}", admin)
    jd = json.loads(bd_d) if bd_d else {}
    check("roles#remove_role rust", st_d == 200 and jd.get("workflow_state") == "inactive", f"st={st_d} bd={bd_d[:200]}")
    st_a, _, bd_a = req(RUST, "POST", f"/api/v1/accounts/{rid}/roles/{new_role_id}/activate", admin)
    ja = json.loads(bd_a) if bd_a else {}
    check("roles#activate_role rust", st_a == 200 and ja.get("workflow_state") == "active", f"st={st_a} bd={bd_a[:200]}")

# 5. account_notifications#create, update, close, remove on Rust
st, _, bd = req(RUST, "POST", f"/api/v1/accounts/{rid}/account_notifications", admin, {
    "account_notification": {
        "subject": "Rust Alert",
        "message": "Plain text body",
        "start_at": "2026-11-23T00:00:00Z",
        "end_at": "2026-11-30T00:00:00Z",
        "icon": "information",
    }
})
j = json.loads(bd) if bd else {}
check("account_notifications#create rust", st == 200 and j.get("subject") == "Rust Alert", f"st={st} bd={bd[:200]}")
nid = j.get("id")
if nid:
    st_u, _, bd_u = req(RUST, "PUT", f"/api/v1/accounts/{rid}/account_notifications/{nid}", admin, {
        "account_notification": {"subject": "Rust Alert Updated"}
    })
    check("account_notifications#update rust", st_u == 200 and json.loads(bd_u).get("subject") == "Rust Alert Updated", f"st={st_u} bd={bd_u[:200]}")
    st_c, _, bd_c = req(RUST, "DELETE", f"/api/v1/accounts/{rid}/account_notifications/{nid}", student)
    check("account_notifications#close student rust", st_c == 200, f"st={st_c}")
    st_rm, _, bd_rm = req(RUST, "DELETE", f"/api/v1/accounts/{rid}/account_notifications/{nid}?remove=true", admin)
    check("account_notifications#remove admin rust", st_rm == 200, f"st={st_rm}")

# 6. csp_settings writes on Rust + verify Rails agrees on readback
st, _, bd = req(RUST, "PUT", f"/api/v1/accounts/{rid}/csp_settings", admin, {"status": "enabled"})
check("csp#enable account rust", st == 200 and json.loads(bd).get("enabled") is True, f"st={st} bd={bd[:200]}")
st_d, _, bd_d = req(RUST, "POST", f"/api/v1/accounts/{rid}/csp_settings/domains", admin, {"domain": "example.org"})
check("csp#add_domain rust", st_d == 200 and "example.org" in json.loads(bd_d).get("current_account_whitelist", []), f"st={st_d} bd={bd_d[:200]}")
st_b, _, bd_b = req(RUST, "POST", f"/api/v1/accounts/{rid}/csp_settings/domains/batch_create", admin, {"domains": ["foo.org", "bar.org"]})
check("csp#batch_create rust", st_b == 200 and "foo.org" in json.loads(bd_b).get("current_account_whitelist", []), f"st={st_b} bd={bd_b[:200]}")
st_rm, _, bd_rm = req(RUST, "DELETE", f"/api/v1/accounts/{rid}/csp_settings/domains", admin, {"domain": "bar.org"})
check("csp#remove_domain rust", st_rm == 200 and "bar.org" not in json.loads(bd_rm).get("current_account_whitelist", []), f"st={st_rm} bd={bd_rm[:200]}")
st_l, _, bd_l = req(RUST, "PUT", f"/api/v1/accounts/{rid}/csp_settings/lock", admin, {"settings_locked": True})
check("csp#lock rust", st_l == 200 and json.loads(bd_l).get("settings_locked") is True, f"st={st_l} bd={bd_l[:200]}")
st_r, _, bd_r = req(RAILS, "GET", f"/api/v1/accounts/{rid}/csp_settings", admin)
st_x, _, bd_x = req(RUST, "GET", f"/api/v1/accounts/{rid}/csp_settings", admin)
check("csp#readback rails==rust", st_r == st_x == 200 and json.loads(bd_r) == json.loads(bd_x), f"rails={bd_r[:200]} rust={bd_x[:200]}")
req(RUST, "PUT", f"/api/v1/accounts/{rid}/csp_settings/lock", admin, {"settings_locked": False})
req(RUST, "PUT", f"/api/v1/accounts/{rid}/csp_settings", admin, {"status": "disabled"})

# 7. account_reports#create, abort, destroy on Rust
st, _, bd = req(RUST, "POST", f"/api/v1/accounts/{rid}/reports/student_assignment_outcome_map_csv", admin, {})
j = json.loads(bd) if bd else {}
check("reports#create rust", st == 200 and j.get("status") == "created" and j.get("report") == "student_assignment_outcome_map_csv", f"st={st} bd={bd[:200]}")
rep2_id = j.get("id")
if rep2_id:
    st_dup, _, _ = req(RUST, "POST", f"/api/v1/accounts/{rid}/reports/student_assignment_outcome_map_csv", admin, {})
    check("reports#create duplicate 409 rust", st_dup == 409, f"st={st_dup}")
    st_ab, _, bd_ab = req(RUST, "PUT", f"/api/v1/accounts/{rid}/reports/student_assignment_outcome_map_csv/{rep2_id}/abort", admin)
    check("reports#abort rust", st_ab == 200 and json.loads(bd_ab).get("status") == "aborted", f"st={st_ab} bd={bd_ab[:200]}")
    st_del, _, bd_del = req(RUST, "DELETE", f"/api/v1/accounts/{rid}/reports/student_assignment_outcome_map_csv/{rep2_id}", admin)
    check("reports#destroy rust", st_del == 200 and json.loads(bd_del).get("status") == "deleted", f"st={st_del} bd={bd_del[:200]}")

# 8. shared_brand_configs#create, update, destroy on Rust
st, _, bd = req(RUST, "POST", f"/api/v1/accounts/{rid}/shared_brand_configs", admin, {
    "shared_brand_config": {"name": "Rust Theme", "brand_config_md5": md5}
})
j = json.loads(bd) if bd else {}
check("shared_brand_configs#create rust", st == 201 and j.get("name") == "Rust Theme", f"st={st} bd={bd[:200]}")
sbc_id = j.get("id")
if sbc_id:
    st_u, _, bd_u = req(RUST, "PUT", f"/api/v1/accounts/{rid}/shared_brand_configs/{sbc_id}", admin, {
        "shared_brand_config": {"name": "Rust Theme 2"}
    })
    check("shared_brand_configs#update rust", st_u == 200 and json.loads(bd_u).get("name") == "Rust Theme 2", f"st={st_u} bd={bd_u[:200]}")
    st_d, _, bd_d = req(RUST, "DELETE", f"/api/v1/shared_brand_configs/{sbc_id}", admin)
    check("shared_brand_configs#destroy rust", st_d == 200 and json.loads(bd_d).get("id") == sbc_id, f"st={st_d} bd={bd_d[:200]}")

print(f"\nWRITES SUMMARY: PASS={PASS} FAIL={FAIL}")
sys.exit(0 if FAIL == 0 else 1)
