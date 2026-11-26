#!/usr/bin/env python3
"""Gate 1 HTTP parity for courses#update (API complex fields + web form)."""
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

term = setup["term_id"]
api_cases = [
    ("api_full_complex", setup["c_full"], "admin",
     {"offer": True, "course": {
         "name": "Updated Name", "course_code": "UPD-1", "sis_course_id": "NEW-RAILS",
         "start_at": "2012-03-01T00:00:00Z", "end_at": "2012-03-30T23:59:59Z",
         "license": "public_domain", "is_public": True, "term_id": term,
         "public_syllabus": True, "public_description": "new desc",
         "allow_wiki_comments": True, "allow_student_forum_attachments": True,
         "open_enrollment": True, "self_enrollment": True, "hide_final_grades": False,
         "apply_assignment_group_weights": True, "restrict_enrollments_to_course_dates": True,
         "default_view": "syllabus", "course_format": "on_campus", "time_zone": "Pacific/Honolulu",
     }},
     {"offer": True, "course": {
         "name": "Updated Name", "course_code": "UPD-1", "sis_course_id": "NEW-RUST",
         "start_at": "2012-03-01T00:00:00Z", "end_at": "2012-03-30T23:59:59Z",
         "license": "public_domain", "is_public": True, "term_id": term,
         "public_syllabus": True, "public_description": "new desc",
         "allow_wiki_comments": True, "allow_student_forum_attachments": True,
         "open_enrollment": True, "self_enrollment": True, "hide_final_grades": False,
         "apply_assignment_group_weights": True, "restrict_enrollments_to_course_dates": True,
         "default_view": "syllabus", "course_format": "on_campus", "time_zone": "Pacific/Honolulu",
     }}),
    ("api_visibility_institution", setup["c_vis"], "admin",
     {"course": {"course_visibility": "institution", "friendly_name": "Friendly Vis"}}, None),
    ("api_horizon_learning_library", setup["c_horizon"], "h_admin",
     {"course": {"career_learning_library_only": True}}, None),
    ("api_horizon_non_horizon_forced_false", setup["c_vis"], "admin",
     {"course": {"career_learning_library_only": True}}, None),
    ("api_horizon_flag_missing_400", setup["c_vis"], "admin",
     {"course": {"horizon_course": True}}, None),
    ("api_refused_student", setup["c_vis"], "student",
     {"course": {"name": "Nope"}}, None),
    ("api_refused_anon", setup["c_vis"], None,
     {"course": {"name": "Nope"}}, None),
]

ok = total = 0
for name, pair, who, b1, b2 in api_cases:
    total += 1
    if b2 is None:
        b2 = b1
    st1, _, raw1 = api_call(rails_url, "PUT", f"/api/v1/courses/{pair[0]}", who, b1)
    st2, _, raw2 = api_call(rust_url, "PUT", f"/api/v1/courses/{pair[1]}", who, b2)
    try:
        j1, j2 = norm(json.loads(raw1), pair[0]), norm(json.loads(raw2), pair[1])
    except Exception:
        j1, j2 = raw1, raw2
    if st1 == st2 and j1 == j2:
        print(f"PASS {name} ({st1})")
        ok += 1
    else:
        print(f"FAIL {name}: rails={st1} rust={st2}")
        print("  RAILS:", json.dumps(j1, sort_keys=True)[:500])
        print("  RUST :", json.dumps(j2, sort_keys=True)[:500])

web_cases = [
    ("web_html_patch", setup["c_web"], "teacher",
     {"_method": "patch", "course[name]": "Web Renamed", "course[hide_final_grades]": "1"}, "text/html"),
    ("web_json_put", setup["c_web_json"], "teacher",
     {"_method": "put", "course[name]": "Web JSON Renamed"}, "application/json"),
    ("web_for_reload", setup["c_web"], "teacher",
     {"_method": "patch", "for_reload": "true"}, "text/html"),
    ("web_refused_student", setup["c_web"], "student",
     {"_method": "patch", "course[name]": "Hacked"}, "text/html"),
]
for name, pair, who, form, accept in web_cases:
    total += 1
    st1, loc1, raw1 = web_post(rails_url, pair[0], who, form, accept)
    st2, loc2, raw2 = web_post(rust_url, pair[1], who, form, accept)
    l1 = norm(loc1, pair[0]) if loc1 else None
    l2 = norm(loc2, pair[1]) if loc2 else None
    if accept == "application/json":
        try:
            j1, j2 = norm(json.loads(raw1), pair[0]), norm(json.loads(raw2), pair[1])
        except Exception:
            j1, j2 = raw1, raw2
        same = (st1 == st2 and l1 == l2 and j1 == j2)
    else:
        same = (st1 == st2 and l1 == l2)
        j1, j2 = loc1, loc2
    if same:
        print(f"PASS {name} ({st1} loc={l1})")
        ok += 1
    else:
        print(f"FAIL {name}: rails=({st1}, {l1}) rust=({st2}, {l2})")
        if accept == "application/json":
            print("  RAILS:", json.dumps(j1, sort_keys=True)[:500])
            print("  RUST :", json.dumps(j2, sort_keys=True)[:500])

print(f"\n{ok}/{total} identical")
sys.exit(0 if ok == total else 1)
