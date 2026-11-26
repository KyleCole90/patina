#!/usr/bin/env python3
"""Gate 1 for courses#student_view and courses#leave_student_view."""
import json, sys, urllib.error, urllib.parse, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
U = setup["users"]
c1 = setup["c1"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None

opener = urllib.request.build_opener(NoRedirect)

def extract_cookies(headers, cookies):
    for raw in headers.get_all("Set-Cookie") or []:
        pair = raw.split(";", 1)[0]
        if "=" in pair:
            k, v = pair.split("=", 1)
            cookies[k.strip()] = v.strip()

def cookie_header(cookies):
    return "; ".join(f"{k}={v}" for k, v in cookies.items())

def login_session(base, who):
    cookies = {}
    if who is None:
        return cookies, None
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": "text/html",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(U[who]["pseudonym"]),
    }
    req = urllib.request.Request(f"{base}/courses/{c1}", headers=h)
    try:
        r = opener.open(req, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    extract_cookies(r.headers, cookies)
    csrf = urllib.parse.unquote(cookies.get("_csrf_token", "")) or None
    return cookies, csrf

def send_post(base, path, form, cookies, csrf, who=None, referer=None):
    data = dict(form)
    if csrf:
        data["authenticity_token"] = csrf
    body = urllib.parse.urlencode(data).encode("utf-8")
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": "text/html",
        "Content-Type": "application/x-www-form-urlencoded",
    }
    if cookies:
        h["Cookie"] = cookie_header(cookies)
    if who is not None:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    if referer:
        h["Referer"] = referer
    req = urllib.request.Request(base + path, data=body, headers=h, method="POST")
    try:
        r = opener.open(req, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    extract_cookies(r.headers, cookies)
    return r.status, r.headers.get("Location")

def check_case(who, path_enter, referer=None):
    out = {}
    for name, base in (("rails", rails_url), ("rust", rust_url)):
        cookies, csrf = login_session(base, who)
        e1 = send_post(base, path_enter, {}, cookies, csrf, who=who, referer=referer)
        e2 = send_post(base, f"/courses/{c1}/student_view", {"_method": "delete"}, cookies, csrf, who=who, referer=referer)
        out[name] = (e1, e2)
    return out["rails"], out["rust"]

CASES = [
    ("teacher_default", "teacher", f"/courses/{c1}/student_view", None),
    ("teacher_referer", "teacher", f"/courses/{c1}/student_view/true", f"http://127.0.0.1:3000/courses/{c1}/assignments"),
    ("admin_default", "admin", f"/courses/{c1}/student_view", None),
    ("student_refused", "student", f"/courses/{c1}/student_view", None),
    ("outsider_refused", "outsider", f"/courses/{c1}/student_view", None),
    ("unauth_refused", None, f"/courses/{c1}/student_view", None),
]

same = diff = 0
for label, who, enter_path, ref in CASES:
    a, b = check_case(who, enter_path, ref)
    if a != b:
        diff += 1
        print(f"DIFF {label}: rails={a!r} rust={b!r}")
    else:
        same += 1
        print(f"same {label}: enter={a[0]} leave={a[1]}")

print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
