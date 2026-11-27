#!/usr/bin/env python3
import json, sys, urllib.error, urllib.parse, urllib.request

rails_base, rust_base, setup_path = sys.argv[1:4]
data = json.load(open(setup_path))

VOLATILE = {"id", "course_id", "course_section_id", "user_id", "created_at", "updated_at", "completed_at", "start_at", "end_at", "last_activity_at"}

def scrub(v):
    if isinstance(v, dict):
        return {k: ("<VOL>" if k in VOLATILE else scrub(val)) for k, val in v.items()}
    if isinstance(v, list):
        return [scrub(x) for x in v]
    return v

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
opener = urllib.request.build_opener(NoRedirect)

def extract_cookies(headers, cookies):
    for raw in headers.get_all("Set-Cookie") or []:
        pair = raw.split(";", 1)[0]
        if "=" in pair:
            k, v = pair.split("=", 1)
            cookies[k.strip()] = v.strip()

def login(base, cid, pid):
    cookies = {}
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(pid)}
    try:
        r = opener.open(urllib.request.Request(f"{base}/courses/{cid}", headers=h), timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    extract_cookies(r.headers, cookies)
    return cookies, urllib.parse.unquote(cookies.get("_csrf_token", "")) or None

def req(base, cid, method, path, pid):
    cookies, csrf = login(base, cid, pid)
    hdrs = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Requested-With": "XMLHttpRequest",
            "X-Canvas-Test-Pseudonym": str(pid)}
    if cookies:
        hdrs["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    if csrf:
        hdrs["X-CSRF-Token"] = csrf
    r = urllib.request.Request(f"{base}{path}", method=method, headers=hdrs, data=b"")
    try:
        with opener.open(r, timeout=30) as resp:
            return resp.status, resp.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

cases = [
    ("refused_unenroll", "DELETE", lambda p: f"/courses/{p['course_id']}/unenroll/{p['unenroll_id']}", data["refused_pseudonym"]),
    ("refused_conclude", "DELETE", lambda p: f"/courses/{p['course_id']}/conclude_user/{p['conclude_id']}", data["refused_pseudonym"]),
    ("refused_unconclude", "POST", lambda p: f"/courses/{p['course_id']}/unconclude_user/{p['unconclude_id']}", data["refused_pseudonym"]),
    ("teacher_unenroll", "DELETE", lambda p: f"/courses/{p['course_id']}/unenroll/{p['unenroll_id']}", data["teacher_pseudonym"]),
    ("teacher_conclude", "DELETE", lambda p: f"/courses/{p['course_id']}/conclude_user/{p['conclude_id']}", data["teacher_pseudonym"]),
    ("teacher_unconclude", "POST", lambda p: f"/courses/{p['course_id']}/unconclude_user/{p['unconclude_id']}", data["teacher_pseudonym"]),
]

diffs = 0
for name, method, path_fn, pid in cases:
    s1, b1 = req(rails_base, data["rails"]["course_id"], method, path_fn(data["rails"]), pid)
    s2, b2 = req(rust_base, data["rust"]["course_id"], method, path_fn(data["rust"]), pid)
    try:
        j1, j2 = scrub(json.loads(b1)), scrub(json.loads(b2))
        ok = (s1 == s2) and (j1 == j2)
    except Exception:
        ok = (s1 == s2) and (b1 == b2)
        j1, j2 = b1[:300], b2[:300]
    if ok:
        print(f"PASS {name} ({s1})")
    else:
        diffs += 1
        print(f"FAIL {name}: rails={s1} rust={s2}\n  rails={j1}\n  rust ={j2}")

sys.exit(1 if diffs else 0)
