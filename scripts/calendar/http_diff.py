#!/usr/bin/env python3
"""HTTP parity diff for the `calendar` route group: sends the same API requests
to Rails and Rust on identical DB state and compares status, headers, ETag/304,
and exact JSON body bytes.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import json, sys, urllib.request, urllib.error, urllib.parse

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]
NOW = setup["now"]

def req(base, method, path, token, body=None, content_type=None, extra=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = "Bearer " + setup[token]
    if content_type:
        h["Content-Type"] = content_type
    h.update(extra or {})
    data = body.encode() if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

s = setup
c1, c2, c3 = s["c1_id"], s["c2_id"], s["c3_id"]
g1 = s["g1_id"]
u1, u2 = s["student1_id"], s["student2_id"]
sub_vis, sub_auto, sub_hidden = s["sub_vis_id"], s["sub_auto_id"], s["sub_hidden_id"]
ag1, ag2, ag3 = s["ag1_id"], s["ag2_id"], s["ag3_id"]
slot1, slot2 = s["slot1_id"], s["slot2_id"]

read_cases = [
    # 1. calendar_events_api#index
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&start_date=2026-11-23&end_date=2026-11-30"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&undated=true"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true&important_dates=true"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true&blackout_date=true"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true&excludes[]=description&excludes[]=child_events"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true&include[]=series_natural_language&per_page=2&page=1"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true&include[]=series_natural_language&per_page=2&page=2"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&type=assignment&all_events=true"),
    ("student1", f"/api/v1/calendar_events?context_codes[]=course_{c1}&type=assignment&all_events=true"),
    ("student1", f"/api/v1/calendar_events?context_codes[]=course_{c1}&type=assignment&all_events=true&include[]=submission"),
    ("student2", f"/api/v1/calendar_events?context_codes[]=course_{c1}&type=assignment&all_events=true"),
    ("teacher", f"/api/v1/calendar_events/assignment_{s['asg1_id']}"),
    ("student1", f"/api/v1/calendar_events/assignment_{s['asg1_id']}"),
    ("tz_user", f"/api/v1/calendar_events?context_codes[]=course_{c1}&start_date=2026-11-23&end_date=2026-11-30"),
    ("tz_user", f"/api/v1/calendar_events?context_codes[]=course_{c1}&type=assignment&all_events=true"),
    ("teacher", f"/api/v1/appointment_groups/{s['ag_group_id']}/groups"),
    ("teacher", f"/api/v1/calendar_events/{s['group_slot_id']}/participants"),
    ("teacher", f"/api/v1/appointment_groups/{s['ag_multi_id']}?include[]=all_context_codes"),
    ("student1", f"/api/v1/calendar_events?context_codes[]=course_{c1}&context_codes[]=course_{c2}&context_codes[]=appointment_group_{s['ag_multi_id']}&all_events=true"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&type=sub_assignment&all_events=true"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c1}&start_date=bad-date"),
    ("student1", f"/api/v1/calendar_events?context_codes[]=user_{u1}&context_codes[]=course_{c1}&context_codes[]=group_{g1}&context_codes[]=account_{sub_vis}&start_date=2026-11-23T00:00:00Z&end_date=2026-11-30T00:00:00Z"),
    ("student1", f"/api/v1/calendar_events?all_events=true"),
    ("student1", f"/api/v1/calendar_events?context_codes[]=course_{c1}&context_codes[]=appointment_group_{ag1}&start_date=2026-11-23&end_date=2026-11-30"),
    ("student2", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true"),
    ("outsider", f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true"),
    ("outsider", f"/api/v1/calendar_events?context_codes[]=course_{c2}&all_events=true"),
    (None, f"/api/v1/calendar_events?context_codes[]=course_{c2}&all_events=true"),
    (None, f"/api/v1/calendar_events?context_codes[]=course_{c1}&all_events=true"),
    ("student1", f"/api/v1/calendar_events?context_codes[]=course_{c3}&all_events=true"),
    ("teacher", f"/api/v1/calendar_events?context_codes[]=course_{c3}&all_events=true"),
    # 2. calendar_events_api#user_index
    ("observer", f"/api/v1/users/{u1}/calendar_events?context_codes[]=course_{c1}&all_events=true"),
    ("admin", f"/api/v1/users/{u1}/calendar_events?context_codes[]=course_{c1}&all_events=true"),
    ("outsider", f"/api/v1/users/{u1}/calendar_events?context_codes[]=course_{c1}&all_events=true"),
    ("student1", f"/api/v1/users/self/calendar_events?all_events=true"),
    # 3. calendar_events_api#show
    ("teacher", f"/api/v1/calendar_events/{s['ev_course_id']}"),
    ("teacher", f"/api/v1/calendar_events/{s['ev_parent_id']}"),
    ("student1", f"/api/v1/calendar_events/{s['ev_series1_id']}?include[]=series_natural_language"),
    ("student1", f"/api/v1/calendar_events/{slot1}"),
    ("outsider", f"/api/v1/calendar_events/{s['ev_course_id']}"),
    ("teacher", "/api/v1/calendar_events/9999999"),
    # 4. calendar_events_api#participants
    ("teacher", f"/api/v1/calendar_events/{slot1}/participants"),
    ("student1", f"/api/v1/calendar_events/{slot1}/participants"),
    ("outsider", f"/api/v1/calendar_events/{slot1}/participants"),
    ("teacher", f"/api/v1/calendar_events/{s['ev_course_id']}/participants"),
    # 5. calendar_events_api#visible_contexts
    ("student1", "/api/v1/calendar_events/visible_contexts"),
    ("teacher", "/api/v1/calendar_events/visible_contexts"),
    # 6. calendar_events_api#get_course_timetable
    ("teacher", f"/api/v1/courses/{c1}/calendar_events/timetable"),
    ("student1", f"/api/v1/courses/{c1}/calendar_events/timetable"),
    # 7. appointment_groups#index
    ("student1", "/api/v1/appointment_groups"),
    ("student1", "/api/v1/appointment_groups?include[]=reserved_times&include[]=participant_count&per_page=50"),
    ("student1", f"/api/v1/appointment_groups?scope=reservable&context_codes[]=course_{c1}&include[]=appointments"),
    ("teacher", "/api/v1/appointment_groups?scope=manageable"),
    ("teacher", "/api/v1/appointment_groups?scope=manageable&include[]=appointments&include[]=child_events&include[]=all_context_codes"),
    ("teacher", "/api/v1/appointment_groups?scope=manageable&per_page=1&page=1"),
    ("teacher", "/api/v1/appointment_groups?scope=manageable&per_page=1&page=2"),
    ("student2", "/api/v1/appointment_groups?scope=reservable"),
    # 8. appointment_groups#show
    ("teacher", f"/api/v1/appointment_groups/{ag1}?include[]=child_events&include[]=all_context_codes"),
    ("student1", f"/api/v1/appointment_groups/{ag1}?include[]=child_events"),
    ("student2", f"/api/v1/appointment_groups/{ag2}"),
    ("teacher", f"/api/v1/appointment_groups/{ag3}"),
    ("student1", f"/api/v1/appointment_groups/{ag3}"),
    # 9. appointment_groups#next_appointment
    ("student1", f"/api/v1/appointment_groups/next_appointment?appointment_group_ids[]={ag1}&appointment_group_ids[]={ag2}"),
    ("student2", f"/api/v1/appointment_groups/next_appointment?appointment_group_ids[]={ag1}&appointment_group_ids[]={ag2}"),
    # 10. appointment_groups#users & #groups
    ("teacher", f"/api/v1/appointment_groups/{ag1}/users"),
    ("teacher", f"/api/v1/appointment_groups/{ag1}/users?registration_status=registered"),
    ("teacher", f"/api/v1/appointment_groups/{ag1}/users?registration_status=unregistered"),
    ("teacher", f"/api/v1/appointment_groups/{ag1}/groups"),
    ("outsider", f"/api/v1/appointment_groups/{ag1}/users"),
    # 11. account_calendars_api#all_calendars, visible_calendars_count, index, show
    ("admin", f"/api/v1/accounts/{s['root_id']}/account_calendars?per_page=50"),
    ("admin", f"/api/v1/accounts/{s['root_id']}/account_calendars?filter=visible&per_page=50"),
    ("admin", f"/api/v1/accounts/{s['root_id']}/account_calendars?filter=hidden&per_page=50"),
    ("admin", f"/api/v1/accounts/{s['root_id']}/account_calendars?search_term=Sub&per_page=50"),
    ("admin", f"/api/v1/accounts/{s['root_id']}/account_calendars?filter=bogus"),
    ("admin", f"/api/v1/accounts/{s['root_id']}/account_calendars?search_term=a"),
    ("student1", f"/api/v1/accounts/{s['root_id']}/account_calendars"),
    ("admin", f"/api/v1/accounts/{s['root_id']}/visible_calendars_count"),
    ("student1", f"/api/v1/accounts/{s['root_id']}/visible_calendars_count"),
    ("student1", "/api/v1/account_calendars?per_page=50"),
    ("student1", "/api/v1/account_calendars?search_term=Sub&per_page=50"),
    ("student1", f"/api/v1/account_calendars/{sub_vis}"),
    ("student1", f"/api/v1/account_calendars/{sub_hidden}"),
    ("admin", f"/api/v1/account_calendars/{sub_hidden}"),
]

diffs = same = 0
for who, path in read_cases:
    for extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        a = req(rails, "GET", path, who, extra=extra)
        b = req(rust, "GET", path, who, extra=extra)
        problems = []
        if a[0] != b[0]:
            problems.append(f"status rails={a[0]} rust={b[0]}")
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"hdr {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag presence: rails={a[1].get('etag')} rust={b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        except ValueError:
            ja, jb = a[2], b[2]
        if ja != jb:
            problems.append(f"body differs:\n    rails: {a[2][:500]!r}\n    rust:  {b[2][:500]!r}")
        elif a[2] != b[2]:
            problems.append(f"body bytes differ (key order/escape):\n    rails: {a[2][:400]!r}\n    rust:  {b[2][:400]!r}")
        if "etag" in b[1]:
            c = req(rust, "GET", path, who, extra={**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                problems.append(f"If-None-Match gave {c[0]}")
        if problems:
            diffs += 1
            print(f"DIFF {who} GET {path} {extra or ''}\n  " + "\n  ".join(problems))
        else:
            same += 1

print(f"READS: {same} of {same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs else 0)
