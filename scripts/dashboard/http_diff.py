#!/usr/bin/env python3
"""Gate 1 HTTP parity for dashboard: compares Rails vs Rust across all ported
read, write, and HTML endpoints on the same DB state."""
import difflib, html.parser, json, re, subprocess, sys, urllib.request, urllib.error

rails, rust, setup_path, restore_cmd, state_cmd = sys.argv[1:6]
s = json.load(open(setup_path))
API_HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def req(base, method, path, who=None, body=None, extra=None, use_cookie=False):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who:
        if use_cookie:
            h["X-Canvas-Test-Pseudonym"] = str(s[who]["pseudonym_id"])
        else:
            h["Authorization"] = "Bearer " + s[who]["token"]
    if extra:
        h.update(extra)
    data = None
    if body is not None:
        if isinstance(body, dict):
            data = json.dumps(body).encode()
            h.setdefault("Content-Type", "application/json")
        else:
            data = body.encode() if isinstance(body, str) else body
            h.setdefault("Content-Type", "application/x-www-form-urlencoded")
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = opener.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

def norm_ts(obj):
    if isinstance(obj, dict):
        return {k: ("<TS>" if k in ("created_at", "updated_at", "deleted_at") and v is not None else norm_ts(v)) for k, v in obj.items()}
    if isinstance(obj, list):
        return [norm_ts(x) for x in obj]
    return obj

# ---------------------------------------------------------------------------
# 1. Read parity (normal + string-ids + ETag/304)
# ---------------------------------------------------------------------------
read_cases = [
    # dashboard_cards
    ("student", "/api/v1/dashboard/dashboard_cards"),
    ("teacher", "/api/v1/dashboard/dashboard_cards"),
    ("clean_student", "/api/v1/dashboard/dashboard_cards"),
    ("outsider", "/api/v1/dashboard/dashboard_cards"),
    (None, "/api/v1/dashboard/dashboard_cards"),
    # show_k5_dashboard
    ("student", "/api/v1/show_k5_dashboard"),
    ("teacher", "/api/v1/show_k5_dashboard"),
    (None, "/api/v1/show_k5_dashboard"),
    # dashboard_positions GET
    ("teacher", f"/api/v1/users/{s['teacher']['id']}/dashboard_positions"),
    ("student", "/api/v1/users/self/dashboard_positions"),
    ("outsider", f"/api/v1/users/{s['teacher']['id']}/dashboard_positions"),
    ("teacher", "/api/v1/users/999999/dashboard_positions"),
    # course_nicknames
    ("student", "/api/v1/users/self/course_nicknames"),
    ("teacher", "/api/v1/users/self/course_nicknames"),
    (None, "/api/v1/users/self/course_nicknames"),
    ("student", f"/api/v1/users/self/course_nicknames/{s['c1']}"),
    ("student", f"/api/v1/users/self/course_nicknames/{s['c2']}"),
    ("student", f"/api/v1/users/self/course_nicknames/{s['other_course']}"),
    ("student", "/api/v1/users/self/course_nicknames/999999"),
    # favorites courses & groups
    ("student", "/api/v1/users/self/favorites/courses"),
    ("teacher", "/api/v1/users/self/favorites/courses"),
    ("teacher", "/api/v1/users/self/favorites/courses?include[]=term&include[]=sections&sort=nickname"),
    ("student", "/api/v1/users/self/favorites/courses?exclude_blueprint_courses=1"),
    ("student", "/api/v1/users/self/favorites/groups"),
    ("teacher", "/api/v1/users/self/favorites/groups"),
    # planner_notes
    ("student", "/api/v1/planner_notes"),
    ("student", f"/api/v1/planner_notes?context_codes[]=user_{s['student']['id']}&context_codes[]=course_{s['c1']}&start_date=2026-12-01&end_date=2026-12-02"),
    ("student", f"/api/v1/planner_notes?context_codes[]=course_{s['c2']}"),
    ("student", "/api/v1/planner_notes?start_date=not-a-date"),
    ("student", f"/api/v1/planner_notes/{s['note1']}"),
    ("student", "/api/v1/planner_notes/999999"),
    ("teacher", "/api/v1/planner_notes"),
    # planner_overrides
    ("student", "/api/v1/planner/overrides"),
    ("student", f"/api/v1/planner/overrides/{s['ov1']}"),
    ("teacher", "/api/v1/planner/overrides"),
    # planner/items (empty range, notes-only range, new_activity empty, bad dates)
    ("clean_student", "/api/v1/planner/items?start_date=2027-01-01T00:00:00Z&end_date=2027-01-31T00:00:00Z"),
    ("clean_student", "/api/v1/planner/items?start_date=2027-01-01T00:00:00Z&filter=new_activity&order=asc"),
    ("student", "/api/v1/planner/items?start_date=2026-11-30T00:00:00Z&end_date=2026-12-05T00:00:00Z&per_page=10"),
    ("student", "/api/v1/planner/items?start_date=2026-11-30T00:00:00Z&end_date=2026-12-05T00:00:00Z&order=desc"),
    ("student", "/api/v1/planner/items?start_date=2026-11-30T00:00:00Z&end_date=2026-12-05T00:00:00Z&filter=incomplete_items"),
    ("student", "/api/v1/planner/items?start_date=2026-11-30T00:00:00Z&end_date=2026-12-05T00:00:00Z&filter=complete_items"),
    ("student", "/api/v1/planner/items?start_date=bad-date"),
    # planner/items observed_user_id authorization (regular + filter=all_ungraded_todo_items)
    ("outsider", f"/api/v1/planner/items?observed_user_id={s['student']['id']}&context_codes[]=course_{s['c1']}&filter=all_ungraded_todo_items&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    ("outsider", f"/api/v1/planner/items?observed_user_id={s['teacher']['id']}&context_codes[]=course_{s['c1']}&filter=all_ungraded_todo_items&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    ("observer", f"/api/v1/planner/items?observed_user_id={s['student']['id']}&context_codes[]=course_{s['c1']}&filter=all_ungraded_todo_items&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    ("observer", f"/api/v1/planner/items?observed_user_id={s['student']['id']}&context_codes[]=course_{s['c2']}&filter=all_ungraded_todo_items&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    ("observer", f"/api/v1/planner/items?observed_user_id={s['student']['id']}&context_codes[]=course_{s['c1']}&context_codes[]=course_{s['c2']}&filter=all_ungraded_todo_items&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    ("observer", f"/api/v1/planner/items?observed_user_id={s['student']['id']}&context_codes[]=course_{s['c1']}&start_date=2026-11-30T00:00:00Z&end_date=2026-12-05T00:00:00Z"),
    ("outsider", f"/api/v1/planner/items?observed_user_id={s['student']['id']}&context_codes[]=user_{s['student']['id']}&start_date=2026-11-30T00:00:00Z&end_date=2026-12-05T00:00:00Z"),
    # wave 3: planner/items with assignments, calendar events, wiki pages, discussions, non-UTC TZ, ungraded_todo_items
    ("student", f"/api/v1/planner/items?context_codes[]=course_{s['c2']}&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    ("student", f"/api/v1/planner/items?context_codes[]=course_{s['c2']}&filter=ungraded_todo_items&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    ("tz_student", f"/api/v1/planner/items?context_codes[]=course_{s['c2']}&start_date=2026-12-15&end_date=2026-12-25"),
    ("teacher", f"/api/v1/planner/items?context_codes[]=course_{s['c1']}&filter=all_ungraded_todo_items&start_date=2026-12-15T00:00:00Z&end_date=2026-12-25T00:00:00Z"),
    # wave 3: todo_items, todo_item_count, upcoming_events, non-empty missing_submissions
    ("teacher", "/api/v1/users/self/todo"),
    ("student", "/api/v1/users/self/todo"),
    ("teacher", "/api/v1/users/self/todo_item_count"),
    ("student", "/api/v1/users/self/todo_item_count"),
    ("student", "/api/v1/users/self/todo_item_count?include[]=ungraded_quizzes"),
    ("student", "/api/v1/users/self/upcoming_events"),
    ("teacher", "/api/v1/users/self/upcoming_events"),
    ("student", f"/api/v1/users/self/missing_submissions?course_ids[]={s['c2']}"),
    ("student", f"/api/v1/users/self/missing_submissions?course_ids[]={s['c2']}&include[]=planner_overrides&include[]=course"),
    # activity_stream/summary
    ("student", f"/api/v1/courses/{s['c1']}/activity_stream/summary"),
    ("student", f"/api/v1/courses/{s['c1']}/activity_stream/summary.json"),
    ("teacher", f"/api/v1/courses/{s['c1']}/activity_stream/summary"),
    ("outsider", f"/api/v1/courses/{s['c1']}/activity_stream/summary"),
    ("student", "/api/v1/users/self/activity_stream/summary"),
    ("student", "/api/v1/users/self/activity_stream/summary?only_active_courses=true"),
    # empty activity_stream
    ("teacher", "/api/v1/users/self/activity_stream"),
    ("teacher", "/api/v1/users/activity_stream.json"),
    (None, "/api/v1/users/self/activity_stream"),
    # missing_submissions (empty)
    ("student", "/api/v1/users/self/missing_submissions?include[]=planner_overrides&filter[]=current_grading_period&filter[]=submittable"),
    ("student", f"/api/v1/users/self/missing_submissions?course_ids[]={s['c1']}"),
    ("outsider", f"/api/v1/users/{s['student']['id']}/missing_submissions"),
    # history
    ("student", "/api/v1/users/self/history"),
    ("admin", f"/api/v1/users/{s['student']['id']}/history"),
    ("outsider", f"/api/v1/users/{s['student']['id']}/history"),
    (None, "/api/v1/users/self/history"),
]

read_same = read_diff = 0
for who, path in read_cases:
    for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        a = req(rails, "GET", path, who, extra=extra)
        b = req(rust, "GET", path, who, extra=extra)
        probs = []
        if a[0] != b[0]:
            probs.append(f"status rails={a[0]} rust={b[0]}")
        for h in API_HEADERS:
            if a[1].get(h) != b[1].get(h):
                probs.append(f"hdr {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            probs.append(f"etag presence rails={a[1].get('etag')} rust={b[1].get('etag')}")
        if a[2] != b[2]:
            try:
                ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
                if ja != jb:
                    probs.append(f"json differs:\n    rails={a[2][:400]!r}\n    rust ={b[2][:400]!r}")
                else:
                    probs.append(f"bytes differ (key order/format):\n    rails={a[2][:300]!r}\n    rust ={b[2][:300]!r}")
            except ValueError:
                probs.append(f"body differs:\n    rails={a[2][:300]!r}\n    rust ={b[2][:300]!r}")
        if "etag" in b[1] and b[0] == 200:
            c = req(rust, "GET", path, who, extra={**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                probs.append(f"If-None-Match gave {c[0]}")
        if probs:
            read_diff += 1
            print(f"READ DIFF {who} {path} {extra or ''}:\n  " + "\n  ".join(probs))
        else:
            read_same += 1

# ---------------------------------------------------------------------------
# 2. Write parity (restore DB before Rails and before Rust; compare response + DB state)
# ---------------------------------------------------------------------------
write_cases = [
    ("PUT", f"/api/v1/users/self/course_nicknames/{s['c2']}?nickname=ChemNick", "student", None),
    ("PUT", f"/api/v1/users/self/course_nicknames/{s['c2']}", "student", None),
    ("PUT", f"/api/v1/users/self/course_nicknames/{s['c2']}?nickname={'x'*65}", "student", None),
    ("DELETE", f"/api/v1/users/self/course_nicknames/{s['c1']}", "student", None),
    ("DELETE", f"/api/v1/users/self/course_nicknames/{s['c2']}", "student", None),
    ("DELETE", "/api/v1/users/self/course_nicknames", "student", None),
    ("POST", f"/api/v1/users/self/favorites/courses/{s['c2']}", "student", None),
    ("DELETE", f"/api/v1/users/self/favorites/courses/{s['c1']}", "student", None),
    ("DELETE", f"/api/v1/users/self/favorites/courses/{s['c2']}", "teacher", None),
    ("DELETE", "/api/v1/users/self/favorites/courses", "teacher", None),
    ("POST", f"/api/v1/users/self/favorites/groups/{s['g2']}", "student", None),
    ("DELETE", f"/api/v1/users/self/favorites/groups/{s['g1']}", "student", None),
    ("DELETE", "/api/v1/users/self/favorites/groups", "student", None),
    ("PUT", f"/api/v1/users/{s['teacher']['id']}/dashboard_positions", "teacher", f"dashboard_positions[course_{s['c1']}]=5"),
    ("PUT", f"/api/v1/users/{s['teacher']['id']}/dashboard_positions", "teacher", f"dashboard_positions[course_{s['c1']}]=9999"),
    ("PUT", f"/api/v1/users/{s['teacher']['id']}/dashboard_positions", "teacher", f"dashboard_positions[course_{s['c1']}]=abc"),
    ("PUT", "/dashboard/view", "student", {"dashboard_view": "planner"}),
    ("PUT", "/dashboard/view", "student", {"dashboard_view": "bogus"}),
    ("POST", "/api/v1/planner_notes", "student", {"title": "Study", "details": "Chapter 2", "todo_date": "2026-12-10", "course_id": s["c1"]}),
    ("PUT", f"/api/v1/planner_notes/{s['note1']}", "student", {"title": "Updated Note", "details": "More details"}),
    ("DELETE", f"/api/v1/planner_notes/{s['note2']}", "student", None),
    ("POST", "/api/v1/planner/overrides", "student", {"plannable_type": "planner_note", "plannable_id": s["note2"], "marked_complete": True}),
    ("PUT", f"/api/v1/planner/overrides/{s['ov1']}", "student", {"marked_complete": False, "dismissed": True}),
    ("DELETE", f"/api/v1/planner/overrides/{s['ov1']}", "student", None),
    ("DELETE", f"/api/v1/users/self/activity_stream/{s['si_ann']}", "student", None),
    ("DELETE", "/api/v1/users/self/activity_stream", "student", None),
    ("DELETE", f"/api/v1/users/self/todo/assignment_{s['assign1']}/grading?permanent=1", "teacher", None),
    ("DELETE", f"/api/v1/users/self/todo/assignment_{s['assign1']}/bogus", "teacher", None),
    # Rack::MethodOverride: POST with _method
    ("POST", f"/api/v1/planner_notes/{s['note1']}", "student", "_method=PUT&title=Via+Override"),
    ("POST", f"/api/v1/planner_notes/{s['note2']}", "student", "_method=delete"),
    ("POST", f"/api/v1/planner_notes/{s['note1']}", "teacher", "_method=PUT&title=Not+Mine"),
    ("POST", f"/api/v1/planner_notes/{s['note2']}", None, "_method=DELETE"),
    ("POST", f"/api/v1/users/self/todo/assignment_{s['assign1']}/grading", "teacher", "_method=DELETE&permanent=1"),
    ("POST", f"/api/v1/users/self/todo/assignment_{s['assign1']}/grading", None, "_method=DELETE"),
    ("POST", f"/dashboard/ignore_stream_item/{s['si_ann']}", "student", "_method=DELETE"),
    ("POST", f"/dashboard/ignore_stream_item/{s['si_ann']}", "outsider", "_method=DELETE"),
    ("DELETE", f"/dashboard/ignore_stream_item/{s['si_ann']}", "student", None),
]

write_same = write_diff = 0
for method, path, who, body in write_cases:
    use_cookie = path == "/dashboard/view" or (path.startswith("/dashboard/ignore_stream_item") and method == "POST")
    subprocess.run(restore_cmd, shell=True, check=True)
    a = req(rails, method, path, who, body=body, use_cookie=use_cookie)
    sa = subprocess.check_output(state_cmd, shell=True, text=True)

    subprocess.run(restore_cmd, shell=True, check=True)
    b = req(rust, method, path, who, body=body, use_cookie=use_cookie)
    sb = subprocess.check_output(state_cmd, shell=True, text=True)

    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    try:
        ja, jb = norm_ts(json.loads(a[2] or b"null")), norm_ts(json.loads(b[2] or b"null"))
    except ValueError:
        ja, jb = a[2], b[2]
    if ja != jb:
        probs.append(f"json differs:\n    rails={ja}\n    rust ={jb}")
    if sa != sb:
        probs.append(f"DB state differs:\n    rails={sa[:400]!r}\n    rust ={sb[:400]!r}")
    if probs:
        write_diff += 1
        print(f"WRITE DIFF {method} {who} {path}:\n  " + "\n  ".join(probs))
    else:
        write_same += 1

# Restore DB after writes before HTML checks
subprocess.run(restore_cmd, shell=True, check=True)

# ---------------------------------------------------------------------------
# 3. HTML parity: GET /, GET /dashboard, GET /dashboard-sidebar, GET /dashboard/stream_items
# ---------------------------------------------------------------------------
def extract_env(html):
    m = re.search(r"^\s*ENV = (\{.*?\});\s*$", html, re.M)
    return json.loads(m.group(1)) if m else None

class DomNorm(html.parser.HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.out = []
        self.in_script = False

    def handle_starttag(self, tag, attrs):
        a = []
        for k, v in sorted(attrs):
            if (tag, k) == ("meta", "content") and v and re.match(r"^[A-Za-z0-9+/=]{40,}$", v):
                v = "<CSRF>"
            if k in ("src", "href") and v:
                v = re.sub(r"token=[A-Za-z0-9_.-]+", "token=<JWT>", v)
            if k == "class" and v:
                v = re.sub(r"\s+", " ", v).strip()
            a.append(f"{k}={v!r}")
        self.out.append(f"<{tag} {' '.join(a)}>".replace(" >", ">"))
        if tag == "script":
            self.in_script = True

    def handle_endtag(self, tag):
        self.out.append(f"</{tag}>")
        if tag == "script":
            self.in_script = False

    def handle_data(self, d):
        if self.in_script and "ENV = " in d:
            self.out.append("<ENV_SCRIPT>")
            return
        t = re.sub(r"\s+", " ", d).strip()
        if t:
            self.out.append(t)

def norm_dom(html):
    p = DomNorm()
    p.feed(html)
    return p.out

html_cases = [
    ("clean_student", "/"),
    ("outsider", "/"),
    ("clean_student", "/dashboard"),
    ("clean_student", "/dashboard-sidebar"),
    ("outsider", "/dashboard-sidebar"),
    ("clean_student", "/dashboard/stream_items"),
    ("outsider", "/dashboard/stream_items"),
    ("widget_student", "/"),
    ("widget_student", "/dashboard"),
    ("teacher", "/"),
    ("teacher", "/dashboard-sidebar"),
    ("admin", "/dashboard-sidebar"),
]
html_same = html_diff = 0
for who, path in html_cases:
    a = req(rails, "GET", path, who, use_cookie=True, extra={"Accept": "text/html"})
    b = req(rust, "GET", path, who, use_cookie=True, extra={"Accept": "text/html"})
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[0] == 301 and a[1].get("location") != b[1].get("location"):
        probs.append(f"location rails={a[1].get('location')} rust={b[1].get('location')}")
    sa, sb = a[2].decode("utf-8", "replace"), b[2].decode("utf-8", "replace")
    if path in ("/", "/dashboard"):
        ea, eb = extract_env(sa), extract_env(sb)
        if ea != eb:
            ka, kb = set(ea or {}), set(eb or {})
            only_a = sorted(ka - kb)
            only_b = sorted(kb - ka)
            changed = {k: (ea[k], eb[k]) for k in sorted(ka & kb) if ea[k] != eb[k]}
            probs.append(f"ENV differs: only_rails={only_a} only_rust={only_b} changed={changed}")
    na, nb = norm_dom(sa), norm_dom(sb)
    if na != nb:
        diff = "\n    ".join(list(difflib.unified_diff(na, nb, fromfile="rails", tofile="rust", n=2))[:40])
        probs.append(f"DOM differs:\n    {diff}")
    if probs:
        html_diff += 1
        print(f"HTML DIFF {who} {path}:\n  " + "\n  ".join(probs))
    else:
        html_same += 1

print(f"READS: {read_same} same, {read_diff} differ")
print(f"WRITES: {write_same} same, {write_diff} differ")
print(f"HTML: {html_same} same, {html_diff} differ")
sys.exit(1 if (read_diff + write_diff + html_diff) > 0 else 0)
