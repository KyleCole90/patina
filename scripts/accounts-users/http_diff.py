#!/usr/bin/env python3
"""Wave 5 Gate 1 HTTP parity + refused-user security tests for `accounts-users`.

Usage: python3 tmp/w5-acc-gate1.py RAILS_URL RUST_URL SETUP_JSON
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


def req(base, method, path, token=None, cookies=None, body=None, content_type=None, accept="*/*"):
    headers = {
        "Host": HOST,
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-11-24T12:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    if cookies:
        headers["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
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


def diff_json(label, method, path, token=None, cookies=None, expect_status=None):
    st_r, _, bd_r, _ = req(RAILS, method, path, token=token, cookies=cookies, accept="application/json")
    st_x, _, bd_x, _ = req(RUST, method, path, token=token, cookies=cookies, accept="application/json")
    if expect_status is not None and (st_r != expect_status or st_x != expect_status):
        record(label, False, f"expected {expect_status}, rails={st_r} rust={st_x}")
        return
    if st_r != st_x:
        record(label, False, f"status rails={st_r} rust={st_x}")
        return
    try:
        jr, jx = json.loads(bd_r), json.loads(bd_x)
        record(label, jr == jx, f"json diff rails={str(jr)[:250]} rust={str(jx)[:250]}")
    except Exception:
        record(label, bd_r == bd_x, f"text diff rails={bd_r[:200]} rust={bd_x[:200]}")


def diff_status_loc(label, method, path, cookies=None, token=None, expect_status=None, loc_suffix=None):
    st_r, hr, _, _ = req(RAILS, method, path, token=token, cookies=cookies, accept="text/html")
    st_x, hx, _, _ = req(RUST, method, path, token=token, cookies=cookies, accept="text/html")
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


def diff_html_markers(label, path, cookies=None, markers=(), forbidden=()):
    st_r, _, bd_r, _ = req(RAILS, "GET", path, cookies=cookies, accept="text/html")
    st_x, _, bd_x, sc_x = req(RUST, "GET", path, cookies=cookies, accept="text/html")
    probs = []
    if st_r != 200 or st_x != 200:
        probs.append(f"status rails={st_r} rust={st_x}")
    for m in markers:
        if m not in bd_r:
            probs.append(f"rails missing {m!r}")
        if m not in bd_x:
            probs.append(f"rust missing {m!r}")
    for f in forbidden:
        if f in bd_x:
            probs.append(f"rust leaked forbidden {f!r}")
    record(label, not probs, "; ".join(probs))
    return bd_x, sc_x


def login_session(base, unique_id, password):
    st, _, body, sc = req(base, "GET", "/login/canvas", accept="text/html")
    m = re.search(r'name="authenticity_token"\s+value="([^"]+)"', body)
    tok = m.group(1) if m else ""
    cookies = dict(sc)
    st2, h2, _, sc2 = req(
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


# Setup fixtures
rid = S["root_id"]
sub_id = S["sub_id"]
admin = S["admin"]
teacher = S["teacher"]
student = S["student"]

# 1. Trailing-slash user colors API (588 reqs) + refused users
diff_json("GET /api/v1/users/self/colors/ (admin)", "GET", "/api/v1/users/self/colors/", token=admin["token"], expect_status=200)
diff_json("GET /api/v1/users/:id/colors/ (self)", "GET", f"/api/v1/users/{student['id']}/colors/", token=student["token"], expect_status=200)
diff_json("REFUSED GET /api/v1/users/self/colors/ (anon)", "GET", "/api/v1/users/self/colors/", expect_status=401)
diff_json("REFUSED GET /api/v1/users/:admin/colors/ (student)", "GET", f"/api/v1/users/{admin['id']}/colors/", token=student["token"], expect_status=403)

# 3. Manageable courses with query filter + .json (29 reqs)
st_t, teacher_cookies = login_session(RUST, teacher["email"], teacher["password"])
record("login_session teacher via Rust", st_t == 302 and "_normandy_session" in teacher_cookies, f"st={st_t}")
# 4. Login pages + security checks (123 reqs)
login_html, login_sc = diff_html_markers(
    "GET /login/canvas (anon classic)",
    "/login/canvas",
    markers=("login_form", "pseudonym_session[unique_id]"),
)
record("GET /login/canvas sets _csrf_token", "_csrf_token" in login_sc, f"cookies={list(login_sc.keys())}")
diff_html_markers(
    "GET /login/canvas/forgot-password (anon)",
    "/login/canvas/forgot-password",
    markers=("login_form", "pseudonym_session[unique_id]"),
)
diff_html_markers(
    "GET /login/canvas/register (anon)",
    "/login/canvas/register",
    markers=("login_form", "pseudonym_session[unique_id]"),
)

# 5. Admin & student sessions
st_a, admin_cookies = login_session(RUST, admin["email"], admin["password"])
record("login_session admin via Rust", st_a == 302 and "_normandy_session" in admin_cookies, f"st={st_a}")
st_s, student_cookies = login_session(RUST, student["email"], student["password"])
record("login_session student via Rust", st_s == 302 and "_normandy_session" in student_cookies, f"st={st_s}")

# 6. Authentication providers page (98 reqs) + REFUSED-USER security checks
diff_html_markers(
    "GET /accounts/:id/authentication_providers (root admin)",
    f"/accounts/{rid}/authentication_providers",
    cookies=admin_cookies,
    markers=("edit_sso_settings", "add-authentication-provider", "Authentication Settings"),
    forbidden=("super-secret-ldap-pw",),
)
diff_status_loc("REFUSED auth_providers (anon)", "GET", f"/accounts/{rid}/authentication_providers", expect_status=302, loc_suffix="/login")
diff_status_loc("REFUSED auth_providers (student)", "GET", f"/accounts/{rid}/authentication_providers", cookies=student_cookies, expect_status=401)
diff_status_loc("REFUSED auth_providers (teacher)", "GET", f"/accounts/{rid}/authentication_providers", cookies=teacher_cookies, expect_status=401)
diff_status_loc("REFUSED auth_providers (sub_account as root admin)", "GET", f"/accounts/{sub_id}/authentication_providers", cookies=admin_cookies, expect_status=302, loc_suffix=f"/accounts/{sub_id}")

# 7. Account HTML pages + refused users (120 reqs)
diff_html_markers("GET /accounts/:id (admin)", f"/accounts/{rid}", cookies=admin_cookies, markers=("course_user_search",))
diff_html_markers("GET /accounts/:id/ (admin)", f"/accounts/{rid}/", cookies=admin_cookies, markers=("course_user_search",))
diff_html_markers("GET /accounts/:id/users (admin)", f"/accounts/{rid}/users", cookies=admin_cookies, markers=("course_user_search",))
diff_html_markers("GET /accounts/:id/permissions (admin)", f"/accounts/{rid}/permissions", cookies=admin_cookies, markers=("permissions_root", "ACCOUNT_ROLES", "COURSE_ROLES"))
diff_html_markers("GET /accounts/:id/sub_accounts (admin)", f"/accounts/{rid}/sub_accounts", cookies=admin_cookies, markers=("sub_account_mount",))
diff_html_markers("GET /accounts/:id/avatars (admin)", f"/accounts/{rid}/avatars", cookies=admin_cookies, markers=("avatars", "submitted_profile"))
diff_html_markers("GET /accounts/:id/calendar_settings (admin first visit)", f"/accounts/{rid}/calendar_settings", cookies=admin_cookies, markers=("account-calendar-settings-container",))
diff_status_loc("REFUSED /accounts/:id/permissions (student)", "GET", f"/accounts/{rid}/permissions", cookies=student_cookies)
diff_status_loc("REFUSED /accounts/:id/sub_accounts (student)", "GET", f"/accounts/{rid}/sub_accounts", cookies=student_cookies)
diff_status_loc("REFUSED /accounts/:id/avatars (student)", "GET", f"/accounts/{rid}/avatars", cookies=student_cookies)

# 8. OAuth2 confirm page + CSRF protection (17 reqs)
if S.get("dev_key_id"):
    dk = S["dev_key_id"]
    redir = urllib.parse.quote("https://oauth.example.test/cb", safe="")
    st_o1, h_o1, _, sc_o1 = req(
        RUST,
        "GET",
        f"/login/oauth2/auth?client_id={dk}&response_type=code&redirect_uri={redir}",
        cookies=student_cookies,
        accept="text/html",
    )
    o_cookies = dict(student_cookies)
    o_cookies.update(sc_o1)
    record("OAuth2 /auth -> 302 /login/oauth2/confirm", st_o1 == 302 and "/login/oauth2/confirm" in h_o1.get("location", ""), f"st={st_o1} loc={h_o1.get('location')}")
    st_o2, _, bd_o2, sc_o2 = req(RUST, "GET", "/login/oauth2/confirm", cookies=o_cookies, accept="text/html")
    o_cookies.update(sc_o2)
    m_csrf = re.search(r'name="custom_csrf_token"[^>]*value="([0-9a-f]{48})"', bd_o2)
    record("GET /login/oauth2/confirm renders custom_csrf_token", st_o2 == 200 and m_csrf is not None and "oauth2_accept_form" in bd_o2, f"st={st_o2} csrf={bool(m_csrf)}")
    # Refused: forged custom_csrf_token on POST /login/oauth2/accept
    st_bad, _, _, _ = req(
        RUST,
        "POST",
        "/login/oauth2/accept",
        cookies=o_cookies,
        body={"custom_csrf_token": "0" * 48},
        content_type="application/x-www-form-urlencoded",
    )
    record("REFUSED OAuth2 /accept with wrong custom_csrf_token", st_bad == 400, f"st={st_bad}")
    # Accepted: valid custom_csrf_token from Rust-rendered /confirm
    if m_csrf:
        st_ok, h_ok, _, _ = req(
            RUST,
            "POST",
            "/login/oauth2/accept",
            cookies=o_cookies,
            body={"custom_csrf_token": m_csrf.group(1)},
            content_type="application/x-www-form-urlencoded",
        )
        record("OAuth2 /accept with Rust custom_csrf_token -> 302 code=", st_ok == 302 and "code=" in h_ok.get("location", ""), f"st={st_ok} loc={h_ok.get('location')}")
    # Refused: unauthenticated GET /login/oauth2/confirm
    diff_status_loc("REFUSED /login/oauth2/confirm (anon)", "GET", "/login/oauth2/confirm", expect_status=302, loc_suffix="/login")

# 9. POST /images/users/:id (_method=put) + POST /accounts/:id (_method=put) + POST /api/v1/users/self/settings (_method=put)
st_av_r, _, _, _ = req(
    RAILS, "POST", f"/images/users/{admin['id']}", cookies=student_cookies,
    body={"_method": "put", "avatar[state]": "approved"},
    content_type="application/x-www-form-urlencoded", accept="application/json",
)
st_av_x, _, _, _ = req(
    RUST, "POST", f"/images/users/{admin['id']}", cookies=student_cookies,
    body={"_method": "put", "avatar[state]": "approved"},
    content_type="application/x-www-form-urlencoded", accept="application/json",
)
record("REFUSED POST /images/users/:admin (student)", st_av_r == st_av_x and st_av_x in (401, 403), f"rails={st_av_r} rust={st_av_x}")

st_av2_x, _, bd_av2_x, _ = req(
    RUST, "POST", f"/images/users/{student['id']}", cookies=admin_cookies,
    body={"_method": "put", "avatar[state]": "approved"},
    content_type="application/x-www-form-urlencoded", accept="application/json",
)
av2_ok = st_av2_x == 200 and json.loads(bd_av2_x).get("avatar_state") == "approved"
record("POST /images/users/:student approved (admin via Rust)", av2_ok, f"st={st_av2_x} body={bd_av2_x[:120]}")

st_av3_x, _, bd_av3_x, _ = req(
    RUST, "POST", f"/images/users/{student['id']}", cookies=admin_cookies,
    body={"_method": "put", "avatar[state]": "none"},
    content_type="application/x-www-form-urlencoded", accept="application/json",
)
av3_j = json.loads(bd_av3_x) if st_av3_x == 200 else {}
record("POST /images/users/:student none (admin via Rust)", st_av3_x == 200 and av3_j.get("avatar_state") == "none" and av3_j.get("avatar_image_url") is None, f"st={st_av3_x} body={bd_av3_x[:120]}")

# Refused & allowed POST /accounts/:id (_method=put)
for lbl, ck, exp_loc in [
    ("REFUSED POST /accounts/:id (anon)", None, "/login"),
    ("REFUSED POST /accounts/:id (student)", student_cookies, "/"),
    ("POST /accounts/:id _method=put (admin)", admin_cookies, f"/accounts/{rid}/settings"),
]:
    st_ar, h_ar, _, _ = req(
        RAILS, "POST", f"/accounts/{rid}", cookies=ck,
        body={"_method": "put", "account[settings][kill_joy]": "0"},
        content_type="application/x-www-form-urlencoded", accept="text/html",
    )
    st_ax, h_ax, _, _ = req(
        RUST, "POST", f"/accounts/{rid}", cookies=ck,
        body={"_method": "put", "account[settings][kill_joy]": "0"},
        content_type="application/x-www-form-urlencoded", accept="text/html",
    )
    lr = urllib.parse.urlparse(h_ar.get("location", "")).path
    lx = urllib.parse.urlparse(h_ax.get("location", "")).path
    record(lbl, st_ar == st_ax == 302 and lr.endswith(exp_loc) and lx.endswith(exp_loc), f"rails=({st_ar},{lr}) rust=({st_ax},{lx})")

# POST /api/v1/users/self/settings (_method=put)
st_sr, _, bd_sr, _ = req(
    RAILS, "POST", "/api/v1/users/self/settings", token=admin["token"],
    body={"_method": "put", "manual_mark_as_read": "false"},
    content_type="application/x-www-form-urlencoded", accept="application/json",
)
st_sx, _, bd_sx, _ = req(
    RUST, "POST", "/api/v1/users/self/settings", token=admin["token"],
    body={"_method": "put", "manual_mark_as_read": "false"},
    content_type="application/x-www-form-urlencoded", accept="application/json",
)
record("POST /api/v1/users/self/settings (_method=put)", st_sr == st_sx == 200 and json.loads(bd_sr) == json.loads(bd_sx), f"rails={st_sr} rust={st_sx}")

# 10. POST /logout (_method=delete) matches Rails
st_lout_x, h_lout_x, _, _ = req(
    RUST,
    "POST",
    "/logout",
    cookies=student_cookies,
    body={"_method": "delete"},
    content_type="application/x-www-form-urlencoded",
)
st_lout_r, h_lout_r, _, _ = req(
    RAILS,
    "POST",
    "/logout",
    cookies=student_cookies,
    body={"_method": "delete"},
    content_type="application/x-www-form-urlencoded",
)
record("POST /logout (_method=delete) matches Rails", st_lout_x == st_lout_r == 302, f"rails={st_lout_r} rust={st_lout_x}")

print(f"\nSUMMARY: {PASS} passed, {FAIL} failed")
sys.exit(0 if FAIL == 0 else 1)
