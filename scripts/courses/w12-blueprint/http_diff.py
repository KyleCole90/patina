#!/usr/bin/env python3
"""Gate 1: courses#update `blueprint` and `blueprint_restrictions*` (API and
web form), on paired courses, then each pair's master template rows."""
import subprocess
import http.cookiejar, json, sys, urllib.error, urllib.parse, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
verify_cmd = sys.argv[4]
U = setup["users"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None

def api_call(base, method, path, who, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.build_opener(NoRedirect).open(req, timeout=30)
        return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.read().decode("utf-8", "replace")

def web_post(base, course_id, who, form, accept="text/html"):
    opener = urllib.request.build_opener(NoRedirect)
    cookies = {}
    def extract_cookies(headers):
        for raw in headers.get_all("Set-Cookie") or []:
            pair = raw.split(";", 1)[0]
            if "=" in pair:
                k, v = pair.split("=", 1)
                cookies[k.strip()] = v.strip()
    if who:
        h0 = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
              "X-Canvas-Test-Pseudonym": str(U[who]["pseudonym"])}
        try:
            r0 = opener.open(urllib.request.Request(f"{base}/courses/{course_id}/settings", headers=h0), timeout=30)
        except urllib.error.HTTPError as e:
            r0 = e
        extract_cookies(r0.headers)
    csrf = urllib.parse.unquote(cookies.get("_csrf_token", "")) or None
    data = dict(form)
    if csrf:
        data["authenticity_token"] = csrf
    body = urllib.parse.urlencode(data).encode("utf-8")
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "Content-Type": "application/x-www-form-urlencoded"}
    if cookies:
        h["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    req = urllib.request.Request(f"{base}/courses/{course_id}", data=body, headers=h, method="POST")
    try:
        r = opener.open(req, timeout=30)
        return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.read().decode("utf-8", "replace")

def norm(obj, cid=None):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("id", "uuid", "created_at", "updated_at", "self_enrollment_code"):
                out[k] = f"<{k}>"
            elif k == "calendar" and isinstance(v, dict) and "ics" in v:
                out[k] = {"ics": "<ics>"}
            elif k == "sis_course_id" and isinstance(v, str) and v.startswith("NEW-"):
                out[k] = "<sis>"
            else:
                out[k] = norm(v, cid)
        return out
    if isinstance(obj, list):
        return [norm(x, cid) for x in obj]
    if isinstance(obj, str) and cid is not None:
        return obj.replace(f"/courses/{cid}", "/courses/<id>")
    return obj

P = setup["pairs"]
api_cases = [
    ("set", "admin", {"course": {"blueprint": True}}),
    ("set_restrict", "admin", {"course": {"blueprint": True, "blueprint_restrictions": {"content": "1", "points": "1", "due_dates": "0"}}}),
    ("restrict", "admin", {"course": {"blueprint_restrictions": {"content": True, "availability_dates": True}}}),
    ("by_type", "admin", {"course": {"use_blueprint_restrictions_by_object_type": "1",
        "blueprint_restrictions_by_object_type": {"assignment": {"content": "1", "points": "0"}, "quiz": {"content": "1"}}}}),
    ("unset", "admin", {"course": {"blueprint": False}}),
    ("reset", "admin", {"course": {"blueprint": "true"}}),
    ("teacher", "teacher", {"course": {"blueprint": True}}),
    ("students", "admin", {"course": {"blueprint": True}}),
]
ok = total = 0
for label, who, body in api_cases:
    total += 1
    a, b = P[label]
    st1, _, raw1 = api_call(rails_url, "PUT", f"/api/v1/courses/{a}", who, body)
    st2, _, raw2 = api_call(rust_url, "PUT", f"/api/v1/courses/{b}", who, body)
    try:
        j1, j2 = norm(json.loads(raw1), a), norm(json.loads(raw2), b)
    except Exception:
        j1, j2 = raw1, raw2
    for j in (j1, j2):
        if isinstance(j, dict):
            j.pop("calendar", None); j.pop("name", None); j.pop("course_code", None)  # per-pair names
    if st1 == st2 and j1 == j2:
        ok += 1; print(f"same api {label} who={who} status={st1}")
    else:
        print(f"DIFF api {label} who={who} rails={st1} rust={st2}\n  R: {json.dumps(j1)[:300]}\n  X: {json.dumps(j2)[:300]}")
# the settings page form
total += 1
a, b = P["web"]
form = {"_method": "patch", "course[blueprint]": "1", "course[blueprint_restrictions][content]": "1",
        "course[blueprint_restrictions][points]": "0", "course[use_blueprint_restrictions_by_object_type]": "0"}
s1, l1, _ = web_post(rails_url, a, "admin", form)
s2, l2, _ = web_post(rust_url, b, "admin", form)
l1 = (l1 or "").replace(str(a), "<id>"); l2 = (l2 or "").replace(str(b), "<id>")
if (s1, l1) == (s2, l2):
    ok += 1; print(f"same web form status={s1} location={l1}")
else:
    print(f"DIFF web form rails={s1} {l1} rust={s2} {l2}")
out = subprocess.run(verify_cmd.split() + [",".join(str(i) for p in P.values() for i in p)], capture_output=True, text=True).stdout
rows = {d["course"]: d["rows"] for d in (json.loads(l) for l in out.splitlines() if l.startswith("{"))}
for label, (a, b) in P.items():
    total += 1
    if rows[a] == rows[b]:
        ok += 1; print(f"same template rows {label}: {[(r['workflow_state'], r['default_restrictions']) for r in rows[a]]}")
    else:
        print(f"DIFF template rows {label}\n  R: {rows[a]}\n  X: {rows[b]}")
print(f"{ok} same, {total - ok} differ, {total} total")
