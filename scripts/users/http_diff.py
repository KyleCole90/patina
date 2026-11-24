#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for route group `users` against Rails and Rust on identical DB state."""
import json, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, setup_path, restore_cmd, state_cmd = sys.argv[1:6]
s = json.load(open(setup_path))

HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def req(base, method, path, token_key, body=None, content_type=None, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if token_key:
        if token_key.endswith("_pseudonym_id"):
            h["X-Canvas-Test-Pseudonym"] = str(s[token_key])
        else:
            h["Authorization"] = "Bearer " + s[token_key]
    data = None
    if body is not None:
        if content_type == "application/json":
            data = json.dumps(body).encode()
            h["Content-Type"] = "application/json"
        else:
            data = urllib.parse.urlencode(body, doseq=True).encode()
            h["Content-Type"] = "application/x-www-form-urlencoded"
    h.update(extra or {})
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = opener.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

def run_cmd(cmd):
    return subprocess.check_output(cmd, shell=True, text=True)

def norm_json(v, normalize_keys=None):
    if isinstance(v, dict):
        out = {}
        for k, val in v.items():
            if normalize_keys and k in normalize_keys:
                out[k] = "<NORM>"
            else:
                out[k] = norm_json(val, normalize_keys)
        return out
    if isinstance(v, list):
        return [norm_json(x, normalize_keys) for x in v]
    return v

read_cases = [
    # Colors
    ("student_token", f"/api/v1/users/self/colors"),
    ("student_token", f"/api/v1/users/{s['student_id']}/colors"),
    ("admin_token", f"/api/v1/users/{s['student_id']}/colors"),
    ("outsider_token", f"/api/v1/users/{s['student_id']}/colors"),
    (None, "/api/v1/users/self/colors"),
    ("student_token", f"/api/v1/users/self/colors/course_{s['course_id']}"),
    ("student_token", f"/api/v1/users/self/colors/course_{s['course2_id']}"),
    # Settings
    ("student_token", "/api/v1/users/self/settings"),
    ("admin_token", f"/api/v1/users/{s['student_id']}/settings"),
    ("outsider_token", f"/api/v1/users/{s['student_id']}/settings"),
    # Tutorial statuses
    ("student_token", "/api/v1/users/self/new_user_tutorial_statuses"),
    ("admin_token", f"/api/v1/users/{s['student_id']}/new_user_tutorial_statuses"),
    # Account users index
    ("admin_token", f"/api/v1/accounts/{s['account_id']}/users"),
    ("admin_token", f"/api/v1/accounts/self/users?sort=username&order=asc"),
    ("admin_token", f"/api/v1/accounts/self/users?sort=username&order=desc"),
    ("admin_token", f"/api/v1/accounts/self/users?sort=email&include[]=email&include[]=uuid"),
    ("admin_token", f"/api/v1/accounts/self/users?enrollment_type=student"),
    ("admin_token", f"/api/v1/accounts/self/users?uuids[]={s['student_uuid']}"),
    ("admin_token", f"/api/v1/accounts/self/users?search_term=Bob"),
    ("admin_token", f"/api/v1/accounts/self/users?search_term=student@example.com"),
    ("student_token", f"/api/v1/accounts/self/users"),
    ("student_pseudonym_id", "/register"),
    ("student_pseudonym_id", "/register_from_website"),
    # User show & profile & avatars
    ("student_token", "/api/v1/users/self"),
    ("admin_token", f"/api/v1/users/{s['student_id']}?include[]=uuid&include[]=last_login"),
    ("outsider_token", f"/api/v1/users/{s['student_id']}"),
    ("student_token", "/api/v1/users/self/profile"),
    ("student_token", f"/api/v1/users/{s['student_id']}/profile.json?include[]=links&include[]=uuid"),
    ("teacher_token", f"/api/v1/users/{s['student_id']}/profile"),
    ("outsider_token", f"/api/v1/users/{s['student_id']}/profile"),
    ("student_token", "/api/v1/users/self/avatars"),
    ("outsider_token", f"/api/v1/users/{s['student_id']}/avatars"),
    # Avatar image redirect (unauthenticated)
    (None, f"/images/users/{s['student_avatar_key']}"),
    (None, "/images/users/bad-sig"),
    # Services, manageable_courses, user_for_merge, grades_for_student (session-authenticated web endpoints)
    ("student_pseudonym_id", "/services"),
    ("teacher_pseudonym_id", f"/users/{s['teacher_id']}/manageable_courses"),
    ("student_pseudonym_id", f"/users/{s['teacher_id']}/manageable_courses"),
    ("admin_pseudonym_id", f"/users/{s['student_id']}/user_for_merge"),
    ("student_pseudonym_id", f"/grades_for_student?enrollment_id={s['student_enrollment_id']}"),
    ("teacher_pseudonym_id", f"/grades_for_student?enrollment_id={s['student_enrollment_id']}"),
    # Custom data GET
    ("student_token", "/api/v1/users/self/custom_data?ns=com.example.app"),
    ("student_token", "/api/v1/users/self/custom_data/profile/color?ns=com.example.app"),
    ("student_token", "/api/v1/users/self/custom_data?ns=missing.ns"),
    ("student_token", "/api/v1/users/self/custom_data"),
    # Comm messages
    ("site_admin_token", f"/api/v1/comm_messages?user_id={s['student_id']}"),
    ("admin_token", f"/api/v1/comm_messages?user_id={s['student_id']}"),
    ("student_token", f"/api/v1/comm_messages?user_id={s['student_id']}"),
    ("site_admin_token", "/api/v1/comm_messages"),
    # Page views
    ("admin_token", f"/api/v1/users/{s['student_id']}/page_views"),
    ("outsider_token", f"/api/v1/users/{s['student_id']}/page_views"),
    # Observees & Observers
    ("observer_token", "/api/v1/users/self/observees"),
    ("observer_token", f"/api/v1/users/self/observees/{s['student_id']}"),
    ("observer_token", f"/api/v1/users/self/observees/{s['outsider_id']}"),
    ("student_token", "/api/v1/users/self/observers"),
    ("student_token", f"/api/v1/users/self/observers/{s['observer_id']}"),
    ("admin_token", f"/api/v1/users/{s['observer_id']}/observees"),
    # Observer alerts & thresholds
    ("observer_token", f"/api/v1/users/self/observer_alerts/{s['student_id']}"),
    ("observer_token", "/api/v1/users/self/observer_alerts/unread_count"),
    ("outsider_token", f"/api/v1/users/{s['observer_id']}/observer_alerts/unread_count"),
    ("observer_token", "/api/v1/users/self/observer_alert_thresholds"),
    ("observer_token", f"/api/v1/users/self/observer_alert_thresholds/{s['threshold_id']}"),
    ("outsider_token", f"/api/v1/users/self/observer_alert_thresholds/{s['threshold_id']}"),
    # Notification preferences
    ("student_token", f"/api/v1/users/self/communication_channels/{s['student_cc_id']}/notification_preferences"),
    ("student_token", f"/api/v1/users/self/communication_channels/email/{s['student_email']}/notification_preferences"),
    ("student_token", f"/api/v1/users/self/communication_channels/{s['student_cc_id']}/notification_preference_categories"),
    ("student_token", f"/api/v1/users/self/communication_channels/{s['student_cc_id']}/notification_preferences/new_announcement"),
    ("student_token", f"/api/v1/users/self/communication_channels/{s['student_cc_id']}/notification_preferences/does_not_exist"),
    # Pandata error path (forbidden dk)
]

write_cases = [
    ("PUT", f"/api/v1/users/self/colors/course_{s['course2_id']}", "student_token", {"hexcode": "aabbcc"}, None, None),
    ("PUT", f"/api/v1/users/self/colors/course_{s['course2_id']}", "student_token", {"hexcode": "nothex"}, None, None),
    ("PUT", "/api/v1/users/self/colors/course_999999", "student_token", {"hexcode": "abcdef"}, None, None),
    ("PUT", "/api/v1/users/self/settings", "student_token", {"collapse_global_nav": "true", "manual_mark_as_read": "false"}, None, None),
    ("PUT", "/api/v1/users/self/text_editor_preference", "student_token", {"text_editor_preference": "rce"}, None, None),
    ("PUT", "/api/v1/users/self/text_editor_preference", "student_token", {"text_editor_preference": ""}, None, None),
    ("PUT", "/api/v1/users/self/files_ui_version_preference", "student_token", {"files_ui_version": "v2"}, None, None),
    ("PUT", "/api/v1/users/self/files_ui_version_preference", "student_token", {"files_ui_version": "v9"}, None, None),
    ("PUT", "/api/v1/users/self/new_user_tutorial_statuses/modules", "student_token", {"collapsed": "true"}, None, None),
    ("PUT", "/api/v1/users/self/new_user_tutorial_statuses/bogus", "student_token", {"collapsed": "true"}, None, None),
    ("PUT", f"/api/v1/users/{s['student_id']}", "admin_token", {"user": {"short_name": "Bobby", "bio": "Updated bio"}}, "application/json", None),
    ("PUT", "/api/v1/users/self/custom_data/app/theme", "student_token", {"ns": "com.example.app", "data": "dark"}, "application/json", None),
    ("PUT", "/api/v1/users/self/custom_data/profile/color/sub", "student_token", {"ns": "com.example.app", "data": "x"}, "application/json", None),
    ("DELETE", "/api/v1/users/self/custom_data/profile/level?ns=com.example.app", "student_token", None, None, None),
    ("PUT", f"/api/v1/users/self/observer_alerts/{s['alert_id']}/read", "observer_token", None, None, None),
    ("POST", "/api/v1/users/self/observer_alert_thresholds", "observer_token",
     {"observer_alert_threshold": {"user_id": s["student_id"], "alert_type": "assignment_missing"}}, "application/json", {"id"}),
    ("POST", "/api/v1/users/self/observer_alert_thresholds", "observer_token",
     {"observer_alert_threshold": {"user_id": s["student_id"], "alert_type": "course_grade_low", "threshold": "95"}}, "application/json", None),
    ("PUT", f"/api/v1/users/self/observer_alert_thresholds/{s['threshold_id']}", "observer_token", {"threshold": "85"}, None, None),
    ("DELETE", f"/api/v1/users/self/observer_alert_thresholds/{s['threshold_id']}", "observer_token", None, None, None),
    ("POST", f"/api/v1/users/{s['student_id']}/observer_pairing_codes", "student_token", None, None, {"code", "expires_at"}),
    ("POST", f"/api/v1/users/{s['outsider_id']}/observer_pairing_codes", "outsider_token", None, None, None),
    ("PUT", f"/api/v1/users/self/communication_channels/{s['student_cc_id']}/notification_preferences/new_announcement",
     "student_token", {"notification_preferences": {"frequency": "never"}}, "application/json", None),
    ("PUT", f"/api/v1/users/self/communication_channels/{s['student_cc_id']}/notification_preference_categories/announcements",
     "student_token", {"notification_preferences": {"frequency": "weekly"}}, "application/json", None),
    ("PUT", f"/api/v1/users/self/communication_channels/{s['student_cc_id']}/notification_preferences",
     "student_token", {"notification_preferences": {"new_announcement": {"frequency": "never"}}}, "application/json", None),
    ("POST", "/api/v1/users/self/pandata_events_token", "student_token", {"app_key": "x"}, None, None),
    ("DELETE", f"/api/v1/users/{s['student_id']}/sessions", "admin_token", None, None, None),
    ("DELETE", "/api/v1/users/mobile_sessions", "student_token", None, None, None),
    ("PUT", f"/api/v1/users/{s['student_id']}", "admin_token", {"user": {"pronouns": "They/Them"}}, "application/json", None),
    ("POST", "/api/v1/accounts/self/users", "admin_token",
     {"user": {"name": "New Admin User", "skip_registration": True}, "pseudonym": {"unique_id": "newadmin@example.com"}, "communication_channel": {"skip_confirmation": True}},
     "application/json", {"id", "uuid", "created_at"}),
    ("POST", f"/courses/{s['course_id']}/user_lists.json", "teacher_pseudonym_id",
     {"user_list": "student@example.com, nonexistent@example.com", "search_type": "email"}, None, None),
    ("POST", f"/accounts/{s['account_id']}/user_lists.json", "admin_pseudonym_id",
     {"user_list": "student@example.com", "search_type": "email"}, None, None),
    ("POST", "/api/v1/users/self/split", "admin_token", None, None, None),
    ("PUT", f"/api/v1/users/{s['student_id']}/merge_into/{s['student2_id']}", "student_token", None, None, None),
    ("PUT", "/profile", "student_pseudonym_id", {"privacy_notice": "1"}, None, None),
]

read_same = read_diff = 0
for tok, path in read_cases:
    for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        a = req(rails, "GET", path, tok, extra=extra)
        b = req(rust, "GET", path, tok, extra=extra)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails={a[0]} rust={b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag presence: rails={a[1].get('etag')} rust={b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
            if ja != jb:
                problems.append(f"json differs:\n    rails={a[2][:400]!r}\n    rust ={b[2][:400]!r}")
            elif a[2] != b[2]:
                problems.append(f"bytes differ (key order/escaping):\n    rails={a[2][:400]!r}\n    rust ={b[2][:400]!r}")
        except ValueError:
            if a[0] != 302 and a[2] != b[2]:
                problems.append(f"body differs:\n    rails={a[2][:200]!r}\n    rust ={b[2][:200]!r}")
        if "etag" in b[1] and b[0] == 200:
            c = req(rust, "GET", path, tok, extra={**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                problems.append(f"rust If-None-Match gave {c[0]}")
        if problems:
            read_diff += 1
            print(f"READ DIFF {tok} {path} {extra or ''}\n  " + "\n  ".join(problems))
        else:
            read_same += 1

write_same = write_diff = 0
for method, path, tok, body, ctype, norm_keys in write_cases:
    run_cmd(restore_cmd)
    a = req(rails, method, path, tok, body=body, content_type=ctype)
    sa = run_cmd(state_cmd)

    run_cmd(restore_cmd)
    b = req(rust, method, path, tok, body=body, content_type=ctype)
    sb = run_cmd(state_cmd)

    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails={a[0]} rust={b[0]}")
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        if norm_json(ja, norm_keys) != norm_json(jb, norm_keys):
            problems.append(f"json differs:\n    rails={a[2][:400]!r}\n    rust ={b[2][:400]!r}")
    except ValueError:
        if a[2] != b[2]:
            problems.append(f"body differs: rails={a[2][:200]!r} rust={b[2][:200]!r}")
    if norm_keys is None and sa != sb:
        # Show first differing line
        la, lb = sa.splitlines(), sb.splitlines()
        diff_lines = [(x, y) for x, y in zip(la, lb) if x != y][:3]
        problems.append(f"db state differs (len {len(la)} vs {len(lb)}): {diff_lines}")
    if problems:
        write_diff += 1
        print(f"WRITE DIFF {method} {path} ({tok})\n  " + "\n  ".join(problems))
    else:
        write_same += 1

run_cmd(restore_cmd)
print(f"READS: {read_same} same, {read_diff} differ")
print(f"WRITES: {write_same} same, {write_diff} differ")
sys.exit(1 if (read_diff or write_diff) else 0)
