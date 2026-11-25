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

st_a, admin_cookies = login_session(RUST, admin["email"], admin["password"])
record("login_session admin", st_a == 302 and "_normandy_session" in admin_cookies, f"st={st_a}")
st_s, student_cookies = login_session(RUST, student["email"], student["password"])
record("login_session student", st_s == 302 and "_normandy_session" in student_cookies, f"st={st_s}")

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

print(f"\nSUMMARY: {PASS} passed, {FAIL} failed")
sys.exit(0 if FAIL == 0 else 1)
