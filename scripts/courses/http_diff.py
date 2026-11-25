#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for the `courses` route group.
Sends read and write requests to Rails and Rust on the same DB state and diffs
status, relevant headers, and response body bytes.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON [RESTORE_CMD]
"""
import json, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails_url = sys.argv[1].rstrip("/")
rust_url = sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
restore_cmd = sys.argv[4] if len(sys.argv) > 4 else None

HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

U = setup["users"]
C = setup["courses"]
ROOT = setup["root_account_id"]
SUB = setup["sub_account_id"]
GRP = setup["group_id"]
AID = setup["assignment_id"]

def send(base, method, path, who=None, session=True, string_ids=False, body=None, content_type=None, extra_headers=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "Accept": "application/json+canvas-string-ids" if string_ids else "application/json",
    }
    if who:
        if session:
            h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
        else:
            h["Authorization"] = "Bearer " + U[who]["token"]
    data = None
    if body is not None:
        if content_type == "application/json":
            data = json.dumps(body).encode("utf-8")
            h["Content-Type"] = "application/json"
        else:
            data = urllib.parse.urlencode(body, doseq=True).encode("utf-8")
            h["Content-Type"] = "application/x-www-form-urlencoded"
    if extra_headers:
        h.update(extra_headers)
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req, timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def compare(a, b, normalize_json=None):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    if ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag presence: rails={a[1].get('etag')!r} rust={b[1].get('etag')!r}")
    ba, bb = a[2], b[2]
    if normalize_json:
        try:
            ja = normalize_json(json.loads(ba))
            jb = normalize_json(json.loads(bb))
            if ja != jb:
                problems.append(f"normalized json differs:\n  rails={ja!r}\n  rust ={jb!r}")
        except Exception as exc:
            problems.append(f"json parse error: {exc}\n  rails={ba[:400]!r}\n  rust ={bb[:400]!r}")
    elif ba != bb:
        sa, sb = ba.decode("utf-8", "replace"), bb.decode("utf-8", "replace")
        k = 0
        while k < min(len(sa), len(sb)) and sa[k] == sb[k]:
            k += 1
        problems.append(
            f"body differs @{k} (len rails={len(sa)} rust={len(sb)}):\n"
            f"  rails=...{sa[max(0, k-40):k+200]!r}\n"
            f"  rust =...{sb[max(0, k-40):k+200]!r}"
        )
    return problems

# ============================================================================
# Read cases
# ============================================================================
READS = []
# 1. courses#api_settings (1,237 reqs)
for cid in [C["c1"], C["c2"], C["c3"], C["c4"], 999999]:
    for who in ["admin", "teacher", "student1", "outsider", None]:
        READS.append(("GET", f"/api/v1/courses/{cid}/settings", who, True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/settings.json", "teacher", True, True))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/settings", "teacher", False, False))

# 2. courses#show API (302 reqs)
for q in [
    "",
    "?include[]=templated_accounts",
    "?include[]=term",
    "?include[]=total_students",
    "?include[]=teachers",
    "?include[]=concluded",
    "?include[]=account",
    "?include[]=subaccount",
    "?include[]=permissions",
    "?include[]=grading_periods&include[]=current_grading_period_scores&include[]=total_scores",
]:
    READS.append(("GET", f"/api/v1/courses/{C['c1']}{q}", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}?include[]=permissions", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c5']}?include[]=templated_accounts", "admin", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}?include[]=syllabus_body", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}.json", "student1", True, True))
READS.append(("GET", f"/api/v1/courses/{C['c1']}", "outsider", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c4']}", "admin", True, False))
READS.append(("GET", f"/api/v1/courses/999999", "admin", True, False))
READS.append(("GET", f"/api/v1/accounts/{ROOT}/courses/{C['c1']}", "admin", True, False))
READS.append(("GET", f"/api/v1/accounts/{SUB}/courses/{C['c2']}", "admin", True, False))
READS.append(("GET", f"/api/v1/accounts/{SUB}/courses/{C['c1']}", "teacher", True, False))

# 3. courses#index & courses#user_index (146 reqs)
for q in [
    "",
    "?enrollment_type=teacher",
    "?enrollment_state=active",
    "?state[]=unpublished",
    "?state[]=available",
    "?state[]=completed",
    "?include[]=term&include[]=sections",
    "?include[]=account&per_page=100",
    "?include[]=total_scores&include[]=current_grading_period_scores",
    "?homeroom=true&per_page=100",
    "?exclude_blueprint_courses=true",
]:
    READS.append(("GET", f"/api/v1/courses{q}", "teacher", True, False))
READS.append(("GET", "/api/v1/courses", "student1", True, True))
READS.append(("GET", "/api/v1/courses?include[]=observed_users", "observer", True, False))
READS.append(("GET", "/api/v1/courses", None, True, False))
READS.append(("GET", f"/api/v1/users/self/courses", "teacher", True, False))
READS.append(("GET", f"/api/v1/users/{U['student1']['id']}/courses", "admin", True, False))
READS.append(("GET", f"/api/v1/users/{U['student1']['id']}/courses", "outsider", True, False))
READS.append(("GET", f"/api/v1/users/999999/courses", "admin", True, False))

# 4. tabs#index (241 reqs)
for who in ["admin", "teacher", "student1", "observer"]:
    READS.append(("GET", f"/api/v1/users/{U[who]['id']}/tabs", who, True, False))
READS.append(("GET", "/api/v1/users/self/tabs", "teacher", True, True))
READS.append(("GET", f"/api/v1/users/{U['student1']['id']}/tabs", "outsider", True, False))
READS.append(("GET", f"/api/v1/users/999999/tabs", "admin", True, False))
for who in ["admin", "teacher", "student1", "outsider"]:
    READS.append(("GET", f"/api/v1/courses/{C['c1']}/tabs", who, True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/tabs", "teacher", True, False))
READS.append(("GET", f"/api/v1/accounts/{ROOT}/tabs", "admin", True, False))
READS.append(("GET", f"/api/v1/accounts/{ROOT}/tabs", "outsider", True, False))
READS.append(("GET", f"/api/v1/groups/{GRP}/tabs", "student1", True, False))
READS.append(("GET", f"/api/v1/groups/{GRP}/tabs", "outsider", True, False))

# 5. users/students/recent_students/student_view_student/content_share_users
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users", "teacher", False, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users?search_term=Stu", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users?search_term=a", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users?enrollment_role=StudentEnrollment", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users?sort=name&order=desc&limit=1", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users?user_id={U['student1']['id']}&per_page=1", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users/{U['student1']['id']}", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users/{U['student1']['id']}?include[]=enrollments", "teacher", True, True))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users/{U['outsider']['id']}", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/users/{U['student1']['id']}", "outsider", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/students", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/students", "outsider", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/recent_students", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/recent_students", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/student_view_student", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/student_view_student", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/content_share_users?search_term=Teacher", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/content_share_users", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/content_share_users?search_term=a", "student1", True, False))

# 6. Misc APIs (link_validation, activity_stream, todo, effective_due_dates, user_progress, bulk_user_progress, permissions, tag conversion status)
READS.append(("GET", f"/api/v1/courses/{C['c1']}/link_validation", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/link_validation", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/link_validation", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/activity_stream", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/activity_stream", "outsider", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/todo", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/todo", "outsider", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/effective_due_dates", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/effective_due_dates?assignment_ids[]={AID}", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/effective_due_dates?assignment_ids[]=bad", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/effective_due_dates", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/users/{U['student1']['id']}/progress", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/users/self/progress", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/users/{U['outsider']['id']}/progress", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/bulk_user_progress", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/bulk_user_progress", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/permissions?permissions[]=manage_grades&permissions[]=read_roster", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/permissions?permissions[]=manage_grades&permissions[]=read_roster", "student1", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/convert_tag_overrides/status", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c2']}/convert_tag_overrides/status", "teacher", True, False))
READS.append(("GET", f"/api/v1/courses/{C['c1']}/convert_tag_overrides/status", "student1", True, False))

def norm_equal_name_ties(obj):
    """Break unstable Ruby sort_by! ties between identically named courses (e.g. write pairs) by id."""
    if isinstance(obj, list) and all(isinstance(x, dict) and "name" in x and "id" in x for x in obj):
        out = []
        i = 0
        while i < len(obj):
            j = i + 1
            while j < len(obj) and obj[j]["name"] == obj[i]["name"]:
                j += 1
            if j - i > 1:
                out.extend(sorted(obj[i:j], key=lambda x: int(x["id"])))
            else:
                out.append(obj[i])
            i = j
        return out
    return obj

same = diffs = 0
for method, path, who, sess, sids in READS:
    a = send(rails_url, method, path, who, sess, sids)
    b = send(rust_url, method, path, who, sess, sids)
    norm = norm_equal_name_ties if (path.startswith("/api/v1/courses?") or path == "/api/v1/courses" or "/courses" in path and path.startswith("/api/v1/users/")) else None
    probs = compare(a, b, normalize_json=norm)
    if probs:
        diffs += 1
        print(f"DIFF {method} {path} who={who} sess={sess} sids={sids}\n  " + "\n  ".join(probs))
    else:
        same += 1

# Conditional GET (304) parity on busiest endpoints
for path, who in [
    (f"/api/v1/courses/{C['c1']}/settings", "teacher"),
    (f"/api/v1/users/{U['teacher']['id']}/tabs", "teacher"),
    (f"/api/v1/courses/{C['c1']}?include[]=templated_accounts", "teacher"),
]:
    r1a = send(rails_url, "GET", path, who)
    r1b = send(rust_url, "GET", path, who)
    ea, eb = r1a[1].get("etag"), r1b[1].get("etag")
    if ea and eb:
        a = send(rails_url, "GET", path, who, extra_headers={"If-None-Match": ea})
        b = send(rust_url, "GET", path, who, extra_headers={"If-None-Match": eb})
        probs = compare(a, b)
        if probs:
            diffs += 1
            print(f"DIFF 304 GET {path}\n  " + "\n  ".join(probs))
        else:
            same += 1

print(f"READS: {same} same, {diffs} differ, {same + diffs} total")

# ============================================================================
# Write / POST / PUT / DELETE cases (paired targets: rails_path vs rust_path)
# ============================================================================
def norm_a11y(obj):
    if isinstance(obj, dict):
        import re
        obj = dict(obj)
        obj.pop("id", None)
        obj.pop("resource_updated_at", None)
        for k in ("resource_url", "resource_scan_path"):
            if isinstance(obj.get(k), str):
                obj[k] = re.sub(r"/courses/\d+/", "/courses/<ID>/", obj[k])
        if isinstance(obj.get("issues"), list):
            for iss in obj["issues"]:
                if isinstance(iss, dict):
                    iss.pop("id", None)
    return obj

def norm_course_pair(obj):
    if isinstance(obj, dict):
        obj = dict(obj)
        obj.pop("id", None)
        obj.pop("uuid", None)
        obj.pop("created_at", None)
        if isinstance(obj.get("calendar"), dict):
            obj["calendar"] = {"ics": "<ICS>"}
    return obj

def norm_tab_pair(obj):
    if isinstance(obj, dict):
        obj = dict(obj)
        for k in ("html_url", "full_url"):
            if isinstance(obj.get(k), str):
                import re
                obj[k] = re.sub(r"/courses/\d+", "/courses/<ID>", obj[k])
    return obj

def norm_progress(obj):
    if isinstance(obj, dict):
        import re
        obj = dict(obj)
        obj.pop("id", None)
        obj.pop("created_at", None)
        obj.pop("updated_at", None)
        obj.pop("context_id", None)
        if isinstance(obj.get("url"), str):
            obj["url"] = re.sub(r"/progress/\d+", "/progress/<ID>", obj["url"])
    return obj

WRITES = [
    ("POST", f"/api/v1/courses/{C['c1']}/ping", None, "teacher", None, None, None),
    ("POST", f"/api/v1/courses/{C['c1']}/preview_html", None, "teacher", {"html": ""}, "form", None),
    ("POST", f"/api/v1/courses/{C['c1']}/preview_html", None, "outsider", {"html": ""}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_settings_a']}/settings", f"/api/v1/courses/{C['c_settings_b']}/settings", "teacher", {"allow_student_discussion_topics": "false", "hide_final_grades": "true", "home_page_announcement_limit": "5"}, "form", None),
    ("POST", f"/api/v1/courses/{C['c_settings_a']}/settings", f"/api/v1/courses/{C['c_settings_b']}/settings", "teacher", {"_method": "put", "show_total_grade_as_points": "true", "show_student_only_module_id": "42"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_settings_a']}/settings", None, "student1", {"hide_final_grades": "true"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", f"/api/v1/courses/{C['c_update_b']}", "teacher", {"course[name]": "Renamed Course", "course[default_view]": "modules", "course[course_color]": "#123456", "course[time_zone]": "Pacific/Honolulu"}, "form", norm_course_pair),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", f"/api/v1/courses/{C['c_update_b']}", "teacher", {"course[apply_assignment_group_weights]": "true"}, "form", norm_course_pair),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", None, "teacher", {"course[default_view]": "bogus"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", None, "teacher", {"course[default_view]": "wiki"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", None, "teacher", {"course[grade_passback_setting]": "bogus"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", None, "student1", {"course[name]": "Hacked"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_tabs_a']}/tabs/assignments", f"/api/v1/courses/{C['c_tabs_b']}/tabs/assignments", "teacher", {"hidden": "true", "position": "3"}, "form", norm_tab_pair),
    ("PUT", f"/api/v1/courses/{C['c_tabs_a']}/tabs/home", None, "teacher", {"hidden": "true"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_tabs_a']}/tabs/assignments", None, "teacher", {"position": "999"}, "form", None),
    ("PUT", f"/api/v1/courses/{C['c_tabs_a']}/tabs/assignments", None, "student1", {"hidden": "true"}, "form", None),
    ("DELETE", f"/api/v1/courses/{C['c_update_a']}", None, "admin", {"event": "bogus"}, "form", None),
    ("DELETE", f"/api/v1/courses/{C['c_update_a']}", None, "student1", {"event": "delete"}, "form", None),
    ("PUT", f"/api/v1/accounts/{ROOT}/courses", None, "admin", {"event": "offer"}, "form", None),
    ("PUT", f"/api/v1/accounts/{ROOT}/courses", None, "admin", {"course_ids[]": [str(C["c1"])], "event": "bad"}, "form", None),
    ("PUT", f"/api/v1/accounts/{ROOT}/courses", None, "student1", {"course_ids[]": [str(C["c1"])], "event": "offer"}, "form", None),
    ("POST", f"/api/v1/courses/{C['c5']}/reset_content", None, "admin", None, None, None),
    ("POST", f"/api/v1/courses/{C['c1']}/reset_content", None, "student1", None, None, None),
    ("POST", f"/api/v1/courses/{C['c_a11y_a']}/syllabus/accessibility/scan", f"/api/v1/courses/{C['c_a11y_b']}/syllabus/accessibility/scan", "teacher", None, None, norm_a11y),
    ("POST", f"/api/v1/courses/{C['c_a11y_a']}/syllabus/accessibility/scan", None, "student1", None, None, None),
    ("POST", f"/api/v1/courses/{C['c2']}/syllabus/accessibility/scan", None, "teacher", None, None, None),
    ("POST", f"/api/v1/courses/{C['c1']}/restore/99", None, "teacher", None, None, None),
    # Wave 4: lifted Ruby job fallbacks & event transitions & new web endpoints
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", f"/api/v1/courses/{C['c_update_b']}", "teacher", {"course[event]": "claim"}, "form", norm_course_pair),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}", f"/api/v1/courses/{C['c_update_b']}", "teacher", {"course[event]": "offer"}, "form", norm_course_pair),
    ("PUT", f"/api/v1/accounts/{ROOT}/courses", f"/api/v1/accounts/{ROOT}/courses", "admin", {"course_ids[]": [str(C["c_settings_a"])], "event": "offer"}, "form", norm_progress),
    ("POST", f"/api/v1/courses/{C['c_update_a']}/link_validation", f"/api/v1/courses/{C['c_update_b']}/link_validation", "teacher", None, None, norm_progress),
    ("POST", f"/api/v1/courses/{C['c_a11y_a']}/syllabus/accessibility/queue_scan", f"/api/v1/courses/{C['c_a11y_b']}/syllabus/accessibility/queue_scan", "teacher", None, None, norm_a11y),
    ("PUT", f"/api/v1/courses/{C['c_update_a']}/convert_tag_overrides", f"/api/v1/courses/{C['c_update_b']}/convert_tag_overrides", "teacher", None, None, None),
    ("POST", f"/courses/{C['c1']}/enroll_users", None, "student1", {"enrollment_type": "StudentEnrollment"}, "form", None),
    ("POST", f"/courses/{C['c1']}/student_view", None, "student1", None, None, None),
    ("GET", f"/courses/{C['c1']}/students", None, "teacher", None, None, None),
]

wsame = wdiffs = 0
for method, path_a, path_b, who, body, ctype, norm in WRITES:
    path_b = path_b or path_a
    a = send(rails_url, method, path_a, who, True, False, body, ctype)
    b = send(rust_url, method, path_b, who, True, False, body, ctype)
    probs = compare(a, b, normalize_json=norm)
    if probs:
        wdiffs += 1
        print(f"WDIFF {method} {path_a} who={who}\n  " + "\n  ".join(probs))
    else:
        wsame += 1

# Post-write persistence check: verify GET after writes also matches!
for label, pa, pb, who, norm in [
    ("settings-after-write", f"/api/v1/courses/{C['c_settings_a']}/settings", f"/api/v1/courses/{C['c_settings_b']}/settings", "teacher", None),
    ("course-after-write", f"/api/v1/courses/{C['c_update_a']}", f"/api/v1/courses/{C['c_update_b']}", "teacher", norm_course_pair),
    ("tabs-after-write", f"/api/v1/courses/{C['c_tabs_a']}/tabs", f"/api/v1/courses/{C['c_tabs_b']}/tabs", "teacher", lambda arr: [norm_tab_pair(x) for x in arr]),
]:
    a = send(rails_url, "GET", pa, who)
    b = send(rust_url, "GET", pb, who)
    probs = compare(a, b, normalize_json=norm)
    if probs:
        wdiffs += 1
        print(f"WDIFF PERSIST {label}\n  " + "\n  ".join(probs))
    else:
        wsame += 1

print(f"WRITES: {wsame} same, {wdiffs} differ, {wsame + wdiffs} total")

# ============================================================================
# HTML page parity (`context#roster`, `courses#link_validator`)
# ============================================================================
import difflib, html.parser, re

HTML_HEADERS = [
    "content-type", "cache-control", "pragma", "content-security-policy",
    "x-frame-options", "x-xss-protection", "x-content-type-options",
    "x-download-options", "x-permitted-cross-domain-policies",
    "referrer-policy", "strict-transport-security", "x-canvas-user-id",
]
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
VOLATILE_ATTRS = {("meta", "content"): re.compile(r"^[A-Za-z0-9+/=]{40,}$")}

def fetch_html(base, path, who):
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(U[who]["pseudonym"]),
    }
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = urllib.request.urlopen(req, timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")

def env_of(page):
    m = ENV_RE.search(page)
    return json.loads(m.group(1)) if m else None

def env_diff(a, b, path="ENV"):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:200]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:200]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
    elif a != b:
        out.append(f"{path}: rails={json.dumps(a)[:200]} rust={json.dumps(b)[:200]}")
    return out

class RegionDom(html.parser.HTMLParser):
    """Extract normalized DOM lines inside specific element IDs plus <title>."""
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}
    def __init__(self, targets=("content", "breadcrumbs")):
        super().__init__(convert_charrefs=True)
        self.targets = set(targets)
        self.lines, self.depth, self.capture_depth = [], 0, None
        self.in_title, self.title = False, ""
    def handle_starttag(self, tag, attrs):
        attr_map = dict(attrs)
        if tag == "title":
            self.in_title = True
        if self.capture_depth is None and attr_map.get("id") in self.targets:
            self.capture_depth = self.depth
        if self.capture_depth is not None:
            parts = []
            for k, v in sorted(attrs):
                v = " ".join((v or "").split())
                if (tag, k) in VOLATILE_ATTRS and VOLATILE_ATTRS[(tag, k)].match(v):
                    v = "<volatile>"
                parts.append(f'{k}="{v}"')
            rel = self.depth - self.capture_depth
            self.lines.append("  " * rel + f"<{tag} {' '.join(parts)}>".replace(" >", ">"))
        if tag not in self.VOID:
            self.depth += 1
    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1
    def handle_endtag(self, tag):
        if tag == "title":
            self.in_title = False
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
            if self.capture_depth is not None and self.depth == self.capture_depth:
                self.capture_depth = None
    def handle_data(self, data):
        if self.in_title:
            self.title += data
        if self.capture_depth is not None:
            text = " ".join(data.split())
            if text:
                rel = self.depth - self.capture_depth
                self.lines.append("  " * rel + text)

def page_regions(html_text):
    t = RegionDom()
    t.feed(html_text)
    return " ".join(t.title.split()), t.lines

HTML_CASES = [
    ("teacher", f"/courses/{C['c1']}/link_validator"),
    ("admin", f"/courses/{C['c1']}/link_validator"),
    ("student1", f"/courses/{C['c1']}/link_validator"),
    ("teacher", f"/courses/{C['c2']}/users"),
    ("admin", f"/courses/{C['c2']}/users"),
    ("student1", f"/courses/{C['c2']}/users"),
    ("teacher", f"/courses/{C['c_settings_a']}"),
    ("student1", f"/courses/{C['c_settings_a']}"),
    ("teacher", f"/courses/{C['c2']}"),
    ("student1", f"/courses/{C['c2']}"),
    ("ta", "/courses"),
    ("student1", "/courses"),
    ("teacher", f"/courses/{C['c2']}/confirm_action"),
    ("teacher", f"/courses/{C['c2']}/users/prior"),
    ("teacher", f"/courses/{C['c2']}/user_services"),
    ("teacher", f"/courses/{C['c2']}/statistics"),
    ("admin", f"/courses/{C['c2']}/copy"),
]

hsame = hdiffs = 0
for who, path in HTML_CASES:
    a = fetch_html(rails_url, path, who)
    b = fetch_html(rust_url, path, who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    for h in HTML_HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ea, eb = env_of(a[2]), env_of(b[2])
    if ea is not None or eb is not None:
        probs += env_diff(ea, eb)
    ta, da = page_regions(a[2])
    tb, db = page_regions(b[2])
    if ta != tb:
        probs.append(f"title: rails={ta!r} rust={tb!r}")
    if da != db:
        diff = list(difflib.unified_diff(da, db, fromfile="rails", tofile="rust", n=2, lineterm=""))
        probs.append("DOM (#breadcrumbs/#content) differs:\n    " + "\n    ".join(diff[:30]))
    if probs:
        hdiffs += 1
        print(f"HDIFF GET {path} who={who}\n  " + "\n  ".join(probs))
    else:
        hsame += 1

print(f"HTML: {hsame} same, {hdiffs} differ, {hsame + hdiffs} total")
sys.exit(1 if (diffs + wdiffs + hdiffs) > 0 else 0)
