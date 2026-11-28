#!/usr/bin/env python3
"""Gate 1: courses#update `syllabus_body` (web form and API) on paired
courses: status, JSON, then body, syllabus_updated_at, audit records."""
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
ok = total = 0
web_cases = [
    ("plain", {"_method": "put", "course[syllabus_body]": "<p>Hello <b>world</b> &amp; friends</p>"}),
    ("script", {"_method": "put", "course[syllabus_body]": "<p onclick=\"x()\">hi</p><script>alert(1)</script><a href=\"http://127.0.0.1:3000/courses/1/pages/a\">l</a>"}),
    ("clear", {"_method": "put", "course[syllabus_body]": ""}),
    ("same", {"_method": "put", "course[syllabus_body]": "<p>old body</p>"}),
    ("unversioned", {"_method": "put", "course[syllabus_body]": "<p>new body</p>"}),
    # the syllabus page form: the summary checkbox rides along unchanged
    ("form", {"_method": "put", "course[syllabus_body]": "<p>form body</p>", "course[syllabus_course_summary]": "1"}),
]
for label, form in web_cases:
    total += 1
    a, b = P[label]
    s1, l1, _ = web_post(rails_url, a, "teacher", form)
    s2, l2, _ = web_post(rust_url, b, "teacher", form)
    l1 = (l1 or "").replace(str(a), "<id>"); l2 = (l2 or "").replace(str(b), "<id>")
    if (s1, l1) == (s2, l2):
        ok += 1; print(f"same web {label} status={s1} location={l1}")
    else:
        print(f"DIFF web {label} rails={s1} {l1} rust={s2} {l2}")
total += 1
a, b = P["api"]
body = {"course": {"syllabus_body": "<h2>Week 1</h2><ul><li>read</li></ul>"}}
st1, _, r1 = api_call(rails_url, "PUT", f"/api/v1/courses/{a}", "teacher", body)
st2, _, r2 = api_call(rust_url, "PUT", f"/api/v1/courses/{b}", "teacher", body)
j1, j2 = norm(json.loads(r1), a), norm(json.loads(r2), b)
for j in (j1, j2):
    for k in ("calendar", "name", "course_code"):
        j.pop(k, None)
if st1 == st2 and j1 == j2:
    ok += 1; print(f"same api status={st1}")
else:
    print(f"DIFF api rails={st1} rust={st2}\n  R: {json.dumps(j1)[:300]}\n  X: {json.dumps(j2)[:300]}")
out = subprocess.run(verify_cmd.split() + [",".join(str(i) for p in P.values() for i in p), setup["t0"]], capture_output=True, text=True).stdout
rows = {d["course"]: d for d in (json.loads(l) for l in out.splitlines() if l.startswith("{"))}
def clean(d):
    d = dict(d); d.pop("course")
    # raw bytes: Rails escapes <, >, & in the stored JSON
    d["audits"] = [{"event_type": x["event_type"], "data": x["data"]} for x in d["audits"]]
    return d
for label, (a, b) in P.items():
    total += 1
    ra, rb = clean(rows[a]), clean(rows[b])
    if ra == rb:
        ok += 1; print(f"same rows {label}: body={ra['body']!r} stamped={ra['stamped']} audits={len(ra['audits'])}")
    else:
        print(f"DIFF rows {label}\n  R: {ra}\n  X: {rb}")
print(f"{ok} same, {total - ok} differ, {total} total")
