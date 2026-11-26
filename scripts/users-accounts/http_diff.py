#!/usr/bin/env python3
"""Wave 6 Gate 1 HTTP parity + refused-user security tests for `users-accounts`.

Usage: python3 -I rust/scripts/users-accounts/http_diff.py RAILS_URL RUST_URL SETUP_JSON
"""
import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

RAILS = sys.argv[1].rstrip("/")
RUST = sys.argv[2].rstrip("/")
S = json.load(open(sys.argv[3]))

HOST = S.get("host", "www.example.com")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


OPENER = urllib.request.build_opener(NoRedirect())

PASS = 0
FAIL = 0


def req(
    base,
    method,
    path,
    token=None,
    cookies=None,
    body=None,
    content_type=None,
    accept="*/*",
    extra_headers=None,
):
    headers = {
        "Host": HOST,
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-11-25T12:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if cookies:
        headers["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    if extra_headers:
        headers.update(extra_headers)
    data = None
    if body is not None:
        if isinstance(body, dict) and content_type == "application/x-www-form-urlencoded":
            data = urllib.parse.urlencode(body, doseq=True).encode("utf-8")
        elif isinstance(body, (dict, list)):
            data = json.dumps(body).encode("utf-8")
            content_type = content_type or "application/json"
        elif isinstance(body, str):
            data = body.encode("utf-8")
        else:
            data = body
        if content_type:
            headers["Content-Type"] = content_type
    r = urllib.request.Request(base + path, data=data, headers=headers, method=method)
    try:
        resp = OPENER.open(r, timeout=20)
        st, hdrs, raw = resp.status, resp.headers, resp.read()
    except urllib.error.HTTPError as e:
        st, hdrs, raw = e.code, e.headers, e.read()
    sc_map = {}
    for sc in hdrs.get_all("Set-Cookie") or []:
        pair = sc.split(";", 1)[0]
        if "=" in pair:
            k, v = pair.split("=", 1)
            sc_map[k.strip()] = v.strip()
    hmap = {k.lower(): v for k, v in hdrs.items()}
    return st, hmap, raw.decode("utf-8", "replace"), sc_map


def record(label, ok, detail=""):
    global PASS, FAIL
    if ok:
        PASS += 1
        print(f"PASS [{label}]")
    else:
        FAIL += 1
        print(f"FAIL [{label}]: {detail}")


def login_session(base, unique_id, password):
    st, _, body, sc = req(base, "GET", "/login/canvas", accept="text/html")
    m = re.search(r'name="authenticity_token"\s+value="([^"]+)"', body)
    tok = m.group(1) if m else ""
    cookies = dict(sc)
    st2, _, _, sc2 = req(
        base,
        "POST",
        "/login/canvas",
        cookies=cookies,
        body={
            "authenticity_token": tok,
            "pseudonym_session[unique_id]": unique_id,
            "pseudonym_session[password]": password,
        },
        content_type="application/x-www-form-urlencoded",
        accept="text/html",
    )
    cookies.update(sc2)
    return st2, cookies


def diff_status_loc(
    label,
    method,
    path,
    cookies=None,
    token=None,
    body=None,
    content_type=None,
    accept="text/html",
    expect_status=None,
    loc_suffix=None,
    extra_headers=None,
):
    st_r, hr, _, scr = req(
        RAILS, method, path, token=token, cookies=cookies, body=body,
        content_type=content_type, accept=accept, extra_headers=extra_headers,
    )
    st_x, hx, _, scx = req(
        RUST, method, path, token=token, cookies=cookies, body=body,
        content_type=content_type, accept=accept, extra_headers=extra_headers,
    )
    lr = urllib.parse.urlparse(hr.get("location", "")).path
    lx = urllib.parse.urlparse(hx.get("location", "")).path
    ok = st_r == st_x
    if expect_status is not None:
        ok = ok and st_x == expect_status
    if loc_suffix is not None:
        ok = ok and lx.endswith(loc_suffix) and lr.endswith(loc_suffix)
    elif st_r in (301, 302, 303):
        ok = ok and lr == lx
    record(label, ok, f"rails=({st_r},{lr}) rust=({st_x},{lx})")
    return (st_r, hr, scr), (st_x, hx, scx)


rid = S["root_id"]
sub_id = S["sub_id"]
course_id = S["course_id"]
admin = S["admin"]
teacher = S["teacher"]
student = S["student"]
plain = S["plain"]

st_a, admin_cookies = login_session(RUST, admin["email"], admin["password"])
record("login_session admin", st_a == 302 and "_normandy_session" in admin_cookies, f"st={st_a}")
st_s, student_cookies = login_session(RUST, student["email"], student["password"])
record("login_session student", st_s == 302 and "_normandy_session" in student_cookies, f"st={st_s}")
st_p, plain_cookies = login_session(RUST, plain["email"], plain["password"])
record("login_session plain", st_p == 302 and "_normandy_session" in plain_cookies, f"st={st_p}")
# Clear time_zone set during /login/canvas so HTML pages exercise Rust Shell::load (matching user_session in specs)
req(RAILS, "PUT", "/api/v1/users/self", token=admin["token"], body={"user": {"time_zone": ""}})
req(RAILS, "PUT", "/api/v1/users/self", token=student["token"], body={"user": {"time_zone": ""}})
req(RAILS, "PUT", "/api/v1/users/self", cookies=plain_cookies, body={"user": {"time_zone": ""}})

# 1. users#masquerade: refused users + start + stop masquerading + open-redirect check
diff_status_loc(
    "REFUSED GET /users/:admin/masquerade (anon)",
    "GET", f"/users/{admin['id']}/masquerade",
    expect_status=302, loc_suffix="/login",
)
diff_status_loc(
    "REFUSED GET /users/:admin/masquerade (student HTML)",
    "GET", f"/users/{admin['id']}/masquerade",
    cookies=student_cookies, accept="text/html", expect_status=401,
)
diff_status_loc(
    "REFUSED POST /users/:admin/masquerade (student HTML)",
    "POST", f"/users/{admin['id']}/masquerade",
    cookies=student_cookies, accept="text/html", expect_status=401,
)
diff_status_loc(
    "REFUSED POST /users/:admin/masquerade (student JSON)",
    "POST", f"/users/{admin['id']}/masquerade",
    cookies=student_cookies, accept="application/json", expect_status=403,
)

# Admin starts masquerading as student via Rust
(_, _, _), (st_m1, h_m1, sc_m1) = diff_status_loc(
    "POST /users/:student/masquerade (admin start)",
    "POST", f"/users/{student['id']}/masquerade",
    cookies=admin_cookies, accept="text/html",
    extra_headers={"Referer": f"http://{HOST}/users/{student['id']}/masquerade"},
    expect_status=302, loc_suffix="/",
)
masq_cookies = dict(admin_cookies)
masq_cookies.update(sc_m1)

# While masquerading as student, admin stops masquerading (POST /users/:admin/masquerade)
(_, _, _), (st_m2, h_m2, sc_m2) = diff_status_loc(
    "POST /users/:admin/masquerade (stop masquerading)",
    "POST", f"/users/{admin['id']}/masquerade",
    cookies=masq_cookies, accept="text/html",
    extra_headers={"Referer": f"http://{HOST}/"},
    expect_status=302, loc_suffix="/",
)
stopped_cookies = dict(masq_cookies)
stopped_cookies.update(sc_m2)

# Verify stop-masquerading actually restored admin identity via /api/v1/users/self
st_self, _, bd_self, _ = req(
    RUST, "GET", "/api/v1/users/self", cookies=stopped_cookies, accept="application/json"
)
self_id = json.loads(bd_self).get("id") if st_self == 200 else None
record("After stop masquerading, /api/v1/users/self is admin", self_id == admin["id"], f"st={st_self} id={self_id}")

# Open-redirect protection on Referer
st_or, h_or, _, _ = req(
    RUST, "POST", f"/users/{student['id']}/masquerade",
    cookies=admin_cookies, accept="text/html",
    extra_headers={"Referer": "https://evil.example/phish"},
)
loc_or = h_or.get("location", "")
record(
    "POST /users/:student/masquerade blocks external Referer",
    st_or == 302 and "evil.example" not in loc_or and loc_or.endswith("/"),
    f"st={st_or} loc={loc_or}",
)

# 2. GET /accounts/:id/settings & POST /accounts/:id (web_update)
def extract_env(html):
    m = re.search(r'^\s*ENV\s*=\s*(\{.*\});\s*$', html, re.MULTILINE)
    return json.loads(m.group(1)) if m else None


# per-request values: CSRF, timing, asset fingerprints
ENV_VOLATILE = {"AUTHENTICITY_TOKEN", "DOMAIN_ROOT_ACCOUNT_UUID", "current_user_session_id", "page_view_update_url", "RAILS_ENVIRONMENT", "DEPLOY_ENV"}


def diff_html_env(label, path, cookies, required_markers):
    st_r, _, bd_r, _ = req(RAILS, "GET", path, cookies=cookies, accept="text/html")
    st_x, _, bd_x, _ = req(RUST, "GET", path, cookies=cookies, accept="text/html")
    er = extract_env(bd_r)
    ex = extract_env(bd_x)
    errs = []
    if st_r != 200 or st_x != 200:
        errs.append(f"status rails={st_r} rust={st_x}")
    if er is None or ex is None:
        errs.append(f"ENV missing rails={er is not None} rust={ex is not None}")
    else:
        for k in sorted(set(er) | set(ex)):
            if k in ENV_VOLATILE:
                continue
            if er.get(k) != ex.get(k):
                errs.append(f"ENV.{k} rails={er.get(k)!r} rust={ex.get(k)!r}")
    for mk in required_markers:
        in_r = mk in bd_r
        in_x = mk in bd_x
        if in_r != in_x or not in_x:
            errs.append(f"marker {mk!r}: rails={in_r} rust={in_x}")
    record(label, not errs, "; ".join(errs))


diff_status_loc(
    "REFUSED GET /accounts/:rid/settings (anon)",
    "GET", f"/accounts/{rid}/settings",
    expect_status=302, loc_suffix="/login",
)
diff_status_loc(
    "REFUSED GET /accounts/:rid/settings (student)",
    "GET", f"/accounts/{rid}/settings",
    cookies=student_cookies, accept="text/html", expect_status=401,
)
diff_html_env(
    "GET /accounts/:rid/settings (root admin)",
    f"/accounts/{rid}/settings",
    admin_cookies,
    ["account_settings", "tab-settings-mount", "tab-quotas-mount", "tab-notifications-mount", "tab-users-mount", "account_name"],
)
diff_html_env(
    "GET /accounts/:sub_id/settings (sub-account admin)",
    f"/accounts/{sub_id}/settings",
    admin_cookies,
    ["account_settings", "tab-settings-mount", "tab-quotas-mount", "account_name"],
)

diff_status_loc(
    "REFUSED POST /accounts/:sub_id (anon)",
    "POST", f"/accounts/{sub_id}",
    body={"_method": "put", "account[name]": "Hacked"},
    content_type="application/x-www-form-urlencoded",
    expect_status=302, loc_suffix="/login",
)
diff_status_loc(
    "REFUSED POST /accounts/:sub_id (student)",
    "POST", f"/accounts/{sub_id}",
    cookies=student_cookies,
    body={"_method": "put", "account[name]": "Hacked"},
    content_type="application/x-www-form-urlencoded",
    expect_status=401,
)

# Admin updates root account settings (empty self_enrollment pruned to nil) via Rust
st_u0, h_u0, _, _ = req(
    RUST, "POST", f"/accounts/{rid}",
    cookies=admin_cookies, accept="text/html",
    body={
        "_method": "put",
        "account[settings][self_enrollment]": "",
        "account[default_storage_quota_mb]": "500",
    },
    content_type="application/x-www-form-urlencoded",
)
loc_u0 = urllib.parse.urlparse(h_u0.get("location", "")).path
st_s0, _, bd_s0, _ = req(
    RAILS, "GET", f"/api/v1/accounts/{rid}/settings", token=admin["token"], accept="application/json"
)
s0_j = json.loads(bd_s0) if st_s0 == 200 else {}
record(
    "POST /accounts/:rid (_method=put root settings via Rust)",
    st_u0 == 302 and loc_u0 == f"/accounts/{rid}/settings" and s0_j.get("self_enrollment") is None,
    f"st={st_u0} loc={loc_u0} self_enrollment={s0_j.get('self_enrollment')!r}",
)

# Admin updates sub-account via Rust POST _method=put, verify + restore
st_u1, h_u1, _, _ = req(
    RUST, "POST", f"/accounts/{sub_id}",
    cookies=admin_cookies, accept="text/html",
    body={
        "_method": "put",
        "account[name]": "W6 Gate1 SubAccount Renamed",
        "account[settings][self_enrollment]": "",
        "account[default_storage_quota_mb]": "600",
    },
    content_type="application/x-www-form-urlencoded",
)
loc_u1 = urllib.parse.urlparse(h_u1.get("location", "")).path
st_chk, _, bd_chk, _ = req(
    RAILS, "GET", f"/api/v1/accounts/{sub_id}", token=admin["token"], accept="application/json"
)
chk_j = json.loads(bd_chk) if st_chk == 200 else {}
record(
    "POST /accounts/:sub_id (_method=put admin via Rust)",
    st_u1 == 302 and loc_u1 == f"/accounts/{sub_id}/settings" and chk_j.get("name") == "W6 Gate1 SubAccount Renamed" and chk_j.get("default_storage_quota_mb") == 600,
    f"st={st_u1} loc={loc_u1} name={chk_j.get('name')!r} quota={chk_j.get('default_storage_quota_mb')!r}",
)
# Restore original name
req(
    RUST, "POST", f"/accounts/{sub_id}",
    cookies=admin_cookies, accept="text/html",
    body={"_method": "put", "account[name]": "W6 Gate1 SubAccount", "account[default_storage_quota_mb]": "500"},
    content_type="application/x-www-form-urlencoded",
)

# 3. Accounts courses_api a11y + accessibility_issue_summary + users batch
def diff_json(label, method, path, token=None, cookies=None, body=None, content_type=None, expect_status=None, ignore_keys=()):
    st_r, _, bd_r, _ = req(
        RAILS, method, path, token=token, cookies=cookies, body=body,
        content_type=content_type, accept="application/json",
    )
    st_x, _, bd_x, _ = req(
        RUST, method, path, token=token, cookies=cookies, body=body,
        content_type=content_type, accept="application/json",
    )
    ok = st_r == st_x and (expect_status is None or st_x == expect_status)
    detail = f"rails={st_r} rust={st_x}"
    if ok:
        try:
            jr = json.loads(bd_r)
            jx = json.loads(bd_x)
            if ignore_keys and isinstance(jr, dict) and isinstance(jx, dict):
                for k in ignore_keys:
                    jr.pop(k, None)
                    jx.pop(k, None)
            if jr != jx:
                ok = False
                if isinstance(jr, dict) and isinstance(jx, dict):
                    diffs = []
                    for k in sorted(set(jr) | set(jx)):
                        if jr.get(k) != jx.get(k):
                            diffs.append(f"{k}: rails={jr.get(k)!r} rust={jx.get(k)!r}")
                    detail = "json diff: " + "; ".join(diffs[:10])
                else:
                    detail = f"json mismatch:\n  rails={str(jr)[:260]}\n  rust ={str(jx)[:260]}"
        except Exception as e:
            ok = False
            detail = f"json parse err: {e}"
    record(label, ok, detail)


diff_json(
    "REFUSED GET /api/v1/accounts/:rid/accessibility_issue_summary (anon)",
    "GET", f"/api/v1/accounts/{rid}/accessibility_issue_summary",
    expect_status=401,
)
diff_json(
    "REFUSED GET /api/v1/accounts/:rid/accessibility_issue_summary (student)",
    "GET", f"/api/v1/accounts/{rid}/accessibility_issue_summary",
    token=student["token"], expect_status=403,
)
diff_json(
    "GET /api/v1/accounts/:rid/accessibility_issue_summary (admin)",
    "GET", f"/api/v1/accounts/{rid}/accessibility_issue_summary",
    token=admin["token"],
)
diff_json(
    "GET /api/v1/accounts/:rid/courses?include[]=accessibility_course_statistic (admin)",
    "GET", f"/api/v1/accounts/{rid}/courses?include[]=accessibility_course_statistic",
    token=admin["token"], expect_status=200,
)
diff_json(
    "REFUSED GET /api/v1/accounts/:rid/courses?include[]=accessibility_course_statistic (student)",
    "GET", f"/api/v1/accounts/{rid}/courses?include[]=accessibility_course_statistic",
    token=student["token"], expect_status=403,
)

# user_lists (account_trusted_ids fix) — session-authenticated web route
diff_json(
    "REFUSED POST /courses/:cid/user_lists.json (student)",
    "POST", f"/courses/{course_id}/user_lists.json",
    cookies=student_cookies,
    body={"v2": "true", "search_type": "cc_path", "user_list": student["email"]},
    content_type="application/x-www-form-urlencoded",
    expect_status=403,
)
diff_json(
    "POST /courses/:cid/user_lists.json (admin v2 cc_path)",
    "POST", f"/courses/{course_id}/user_lists.json",
    cookies=admin_cookies,
    body={"v2": "true", "search_type": "cc_path", "user_list": student["email"]},
    content_type="application/x-www-form-urlencoded",
    expect_status=200,
)

# manageable_courses with query filter & .json
diff_json(
    "GET /users/self/manageable_courses?term=Bio (admin)",
    "GET", "/users/self/manageable_courses?term=Bio",
    cookies=admin_cookies, expect_status=200,
)
diff_json(
    "GET /users/self/manageable_courses.json (admin)",
    "GET", "/users/self/manageable_courses.json",
    cookies=admin_cookies, expect_status=200,
)

for q in ["term=dateless_c", "term=w8chem", "course%5Bname%5D=W8+DATELESS", "term=dateless%25chem",
          "course%5Bname%5D=w6+BIO", f"term={course_id}", "term=nomatch_%25",
          "course%5Bname%5D=&term=Bio", "term=Bio&include%5B%5D=concluded"]:
    diff_json(f"GET /users/self/manageable_courses?{q} (admin)",
              "GET", f"/users/self/manageable_courses?{q}",
              cookies=admin_cookies, expect_status=200)
diff_json(
    "REFUSED GET /users/:admin/manageable_courses?term=Bio (student)",
    "GET", f"/users/{admin['id']}/manageable_courses?term=Bio",
    cookies=student_cookies,
)

# POST /images/users/:id (_method=put) — session-authenticated web route
diff_json(
    "REFUSED POST /images/users/:admin (student)",
    "POST", f"/images/users/{admin['id']}",
    cookies=student_cookies,
    body={"_method": "put", "avatar[state]": "approved"},
    content_type="application/x-www-form-urlencoded",
    expect_status=403,
)
diff_json(
    "POST /images/users/:student (_method=put admin)",
    "POST", f"/images/users/{student['id']}",
    cookies=admin_cookies,
    body={"_method": "put", "avatar[state]": "approved"},
    content_type="application/x-www-form-urlencoded",
    expect_status=200,
    ignore_keys=("updated_at",),
)

# POST /api/v1/users/self/settings (_method=put)
diff_json(
    "POST /api/v1/users/self/settings (_method=put admin)",
    "POST", "/api/v1/users/self/settings",
    token=admin["token"],
    body={"_method": "put", "manual_mark_as_read": "true"},
    content_type="application/x-www-form-urlencoded",
    expect_status=200,
)

# 4. GET /profile/settings (HTML + ENV + refused anon)
diff_status_loc(
    "REFUSED GET /profile/settings (anon)",
    "GET", "/profile/settings",
    expect_status=302, loc_suffix="/login",
)
diff_html_env(
    "GET /profile/settings (plain student — no access tokens, served by Rust)",
    "/profile/settings",
    plain_cookies,
    ["update_profile_form", "user_name", "user_time_zone", "Ways to Contact"],
)
diff_html_env(
    "GET /profile/settings (admin — fallback w/ access tokens)",
    "/profile/settings",
    admin_cookies,
    ["update_profile_form", "user_name", "user_time_zone", "Ways to Contact", "add_access_token_link"],
)

print(f"\nSUMMARY: {PASS} passed, {FAIL} failed")
sys.exit(0 if FAIL == 0 else 1)
