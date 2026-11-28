#!/usr/bin/env python3
"""Gate 1: courses#update from the web with Accept: application/json
(`@course.as_json(methods: ...)`) across course states."""
import http.cookiejar, json, sys, urllib.error, urllib.parse, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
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
cases = [
    ("plain", "teacher", {"_method": "put", "course[name]": "Renamed"}),
    ("license", "teacher", {"_method": "put", "course[default_view]": "syllabus"}),
    ("settings", "teacher", {"_method": "put", "course[public_description]": "desc <b>x</b>"}),
    ("tabs", "teacher", {"_method": "put", "course[course_code]": "WJ2"}),
    ("quota", "teacher", {"_method": "put", "course[name]": "Q"}),
    ("tz", "teacher", {"_method": "put", "course[name]": "TZ", "course[time_zone]": "America/Denver"}),
    ("utc", "teacher", {"_method": "put", "course[time_zone]": "UTC"}),
    ("plain", "student", {"_method": "put", "course[name]": "nope"}),
]
ok = total = 0
for label, who, form in cases:
    total += 1
    a, b = P[label]
    s1, _, r1 = web_post(rails_url, a, who, form, "application/json")
    s2, _, r2 = web_post(rust_url, b, who, form, "application/json")
    try:
        j1, j2 = json.loads(r1), json.loads(r2)
        for j, cid in ((j1, a), (j2, b)):
            c = j.get("course") if isinstance(j, dict) else None
            if c:
                for k in ("id", "created_at", "updated_at", "name", "lti_context_id"):
                    c.pop(k, None)
    except ValueError:
        j1, j2 = r1, r2
    if s1 == s2 and j1 == j2:
        ok += 1; print(f"same {label} who={who} status={s1}")
    else:
        print(f"DIFF {label} who={who} rails={s1} rust={s2}")
        if isinstance(j1, dict) and isinstance(j2, dict) and "course" in j1 and "course" in j2:
            for k in sorted(set(j1["course"]) | set(j2["course"])):
                if j1["course"].get(k) != j2["course"].get(k):
                    print(f"  {k}: R={json.dumps(j1['course'].get(k))[:150]} X={json.dumps(j2['course'].get(k))[:150]}")
        else:
            print(f"  R: {str(j1)[:200]}\n  X: {str(j2)[:200]}")
print(f"{ok} same, {total - ok} differ, {total} total")
