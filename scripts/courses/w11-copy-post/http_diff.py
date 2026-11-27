#!/usr/bin/env python3
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails_base, rust_base, setup_path = sys.argv[1:4]
data = json.load(open(setup_path))
cid = data["course_id"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def extract_cookies(headers, cookies):
    for raw in headers.get_all("Set-Cookie") or []:
        pair = raw.split(";", 1)[0]
        if "=" in pair:
            k, v = pair.split("=", 1)
            cookies[k.strip()] = v.strip()

def login(base, pseudonym_id):
    cookies = {}
    if not pseudonym_id:
        return cookies, None
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(pseudonym_id)}
    req = urllib.request.Request(f"{base}/courses/{cid}", headers=h)
    try:
        r = opener.open(req, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    extract_cookies(r.headers, cookies)
    return cookies, urllib.parse.unquote(cookies.get("_csrf_token", "")) or None

def post(base, path, form, pseudonym_id):
    cookies, csrf = login(base, pseudonym_id)
    d = dict(form)
    if csrf:
        d["authenticity_token"] = csrf
    body = urllib.parse.urlencode(d).encode()
    hdrs = {"Host": "127.0.0.1:3000", "Content-Type": "application/x-www-form-urlencoded", "Accept": "text/html"}
    if cookies:
        hdrs["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    if pseudonym_id:
        hdrs["X-Canvas-Test-Pseudonym"] = str(pseudonym_id)
    r = urllib.request.Request(f"{base}{path}", method="POST", headers=hdrs, data=body)
    try:
        with opener.open(r, timeout=30) as resp:
            return resp.status, resp.headers.get("Location", "")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location", "")

def norm_loc(loc):
    loc = re.sub(r"^https?://[^/]+", "<BASE>", loc)
    return re.sub(r"/courses/\d+/content_migrations", "/courses/<NEW_ID>/content_migrations", loc)

cases = [
    ("copy_full", {"course[name]": "Copied Full", "course[course_code]": "CF101"}, data["admin_pseudonym"]),
    ("copy_selective", {"course[name]": "Copied Sel", "course[course_code]": "CS101", "selective_import": "1"}, data["admin_pseudonym"]),
    ("refused_student", {"course[name]": "Nope"}, data["student_pseudonym"]),
    ("refused_anon", {"course[name]": "Nope"}, None),
]

diffs = 0
for name, form, pid in cases:
    s1, l1 = post(rails_base, f"/courses/{cid}/copy", form, pid)
    s2, l2 = post(rust_base, f"/courses/{cid}/copy", form, pid)
    nl1, nl2 = norm_loc(l1), norm_loc(l2)
    if s1 == s2 and nl1 == nl2:
        print(f"PASS {name} ({s1} -> {nl1})")
    else:
        diffs += 1
        print(f"FAIL {name}: rails=({s1}, {nl1}) rust=({s2}, {nl2})")

sys.exit(1 if diffs else 0)
