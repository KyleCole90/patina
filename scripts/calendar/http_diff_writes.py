#!/usr/bin/env python3
"""Write HTTP parity diff for `calendar`: executes each write against Rails and
against Rust on fresh identical records (or re-reads final DB rows via GET),
normalizing generated IDs and timestamps, and verifies response status, headers,
body, and persisted state match."""
import json, re, sys, urllib.request, urllib.error, urllib.parse

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
NOW = setup["now"]
HEADERS = ["content-type", "cache-control", "pragma", "www-authenticate"]

def req(base, method, path, token, body=None, content_type="application/json"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if token:
        h["Authorization"] = "Bearer " + setup[token]
    if body is not None and content_type:
        h["Content-Type"] = content_type
    data = body.encode() if isinstance(body, str) else body
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()

def normalize(obj, id_map):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k in ("created_at", "updated_at"):
                out[k] = "<TS>"
            elif k == "series_uuid" and isinstance(v, str):
                out[k] = "<UUID>"
            elif k in ("id", "parent_event_id", "appointment_group_id") and isinstance(v, int):
                out[k] = id_map.setdefault(("id", v), len(id_map) + 1)
            elif isinstance(v, str) and k in ("url", "html_url", "reserve_url", "appointment_group_url"):
                s = re.sub(r'/calendar_events/\d+', '/calendar_events/<ID>', v)
                s = re.sub(r'/appointment_groups/\d+', '/appointment_groups/<ID>', s)
                s = re.sub(r'event_id=\d+', 'event_id=<ID>', s)
                out[k] = s
            else:
                out[k] = normalize(v, id_map)
        return out
    if isinstance(obj, list):
        return [normalize(x, id_map) for x in obj]
    return obj

s = setup
c1 = s["c1_id"]
u1 = s["student1_id"]
sub_vis = s["sub_vis_id"]
sub_hidden = s["sub_hidden_id"]
root_id = s["root_id"]

same = diffs = 0

def check(name, a, b, norm=True):
    global same, diffs
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"hdr {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
    na = normalize(ja, {}) if norm else ja
    nb = normalize(jb, {}) if norm else jb
    if na != nb:
        probs.append(f"body differs:\n    rails: {json.dumps(na)[:500]}\n    rust:  {json.dumps(nb)[:500]}")
    elif (list(na.keys()) if isinstance(na, dict) else None) != (list(nb.keys()) if isinstance(nb, dict) else None):
        probs.append(f"key order differs:\n    rails: {list(na.keys())}\n    rust:  {list(nb.keys())}")
    if probs:
        diffs += 1
        print(f"WRITE DIFF [{name}]\n  " + "\n  ".join(probs))
    else:
        same += 1
    return ja, jb

# 1. Create single calendar event (form-encoded + JSON)
form_body = urllib.parse.urlencode({
    "calendar_event[context_code]": f"course_{c1}",
    "calendar_event[title]": "Parity Single Event",
    "calendar_event[description]": "Plain description",
    "calendar_event[location_name]": "Room 42",
    "calendar_event[start_at]": "2026-11-28T14:00:00Z",
    "calendar_event[end_at]": "2026-11-28T15:00:00Z",
    "calendar_event[important_dates]": "true",
})
a = req(rails, "POST", "/api/v1/calendar_events", "teacher", form_body, "application/x-www-form-urlencoded")
b = req(rust, "POST", "/api/v1/calendar_events", "teacher", form_body, "application/x-www-form-urlencoded")
ja, jb = check("create single event", a, b)
rails_ev_id, rust_ev_id = ja["id"], jb["id"]

# Verify GET on both created events matches
check("get created event",
      req(rails, "GET", f"/api/v1/calendar_events/{rails_ev_id}", "teacher"),
      req(rust, "GET", f"/api/v1/calendar_events/{rust_ev_id}", "teacher"))

# 2. Create all-day event via .json path
json_body = json.dumps({
    "calendar_event": {
        "context_code": f"course_{c1}",
        "title": "Parity All Day",
        "start_at": "2026-11-29T00:00:00Z",
        "end_at": "2026-11-29T00:00:00Z",
        "all_day": True,
        "blackout_date": True,
    }
})
a = req(rails, "POST", "/api/v1/calendar_events.json", "teacher", json_body)
b = req(rust, "POST", "/api/v1/calendar_events.json", "teacher", json_body)
check("create all_day .json", a, b)

# 2b. Trailing-slash create path, with the empty web_conference the Calendar UI sends
slash_body = urllib.parse.urlencode({
    "calendar_event[context_code]": f"course_{c1}",
    "calendar_event[title]": "Parity Slash Event",
    "calendar_event[start_at]": "2026-11-30T14:00:00Z",
    "calendar_event[end_at]": "2026-11-30T15:00:00Z",
    "calendar_event[web_conference]": "",
})
check("create via trailing slash",
      req(rails, "POST", "/api/v1/calendar_events/", "teacher", slash_body, "application/x-www-form-urlencoded"),
      req(rust, "POST", "/api/v1/calendar_events/", "teacher", slash_body, "application/x-www-form-urlencoded"))
check("create via trailing slash, refused student",
      req(rails, "POST", "/api/v1/calendar_events/", "student1", slash_body, "application/x-www-form-urlencoded"),
      req(rust, "POST", "/api/v1/calendar_events/", "student1", slash_body, "application/x-www-form-urlencoded"))

# 3. Create duplicated event (daily x 2 with iterator)
dup_body = json.dumps({
    "calendar_event": {
        "context_code": f"course_{c1}",
        "title": "Lab Session",
        "start_at": "2026-12-01T10:00:00Z",
        "end_at": "2026-12-01T11:00:00Z",
        "duplicate": {"count": 2, "interval": 1, "frequency": "daily", "append_iterator": True},
    }
})
a = req(rails, "POST", "/api/v1/calendar_events", "teacher", dup_body)
b = req(rust, "POST", "/api/v1/calendar_events", "teacher", dup_body)
check("create duplicate events", a, b)

# 4. Create unauthorized & >200 limit
check("create unauthorized",
      req(rails, "POST", "/api/v1/calendar_events", "student1", json_body),
      req(rust, "POST", "/api/v1/calendar_events", "student1", json_body))
too_many = json.dumps({"calendar_event": {"context_code": f"course_{c1}", "title": "Too many", "duplicate": {"count": 201}}})
check("create >200 duplicate limit",
      req(rails, "POST", "/api/v1/calendar_events", "teacher", too_many),
      req(rust, "POST", "/api/v1/calendar_events", "teacher", too_many))

# 5. Update event
upd_body = json.dumps({
    "calendar_event": {
        "title": "Parity Updated Event",
        "location_address": "Building B",
        "start_at": "2026-11-28T16:00:00Z",
        "end_at": "2026-11-28T17:30:00Z",
    }
})
check("update event",
      req(rails, "PUT", f"/api/v1/calendar_events/{rails_ev_id}", "teacher", upd_body),
      req(rust, "PUT", f"/api/v1/calendar_events/{rust_ev_id}", "teacher", upd_body))

# 6. Delete event
check("delete event",
      req(rails, "DELETE", f"/api/v1/calendar_events/{rails_ev_id}", "teacher"),
      req(rust, "DELETE", f"/api/v1/calendar_events/{rust_ev_id}", "teacher"))

# 7. save_selected_contexts & save_enabled_account_calendars
sel_body = json.dumps({"selected_contexts": [f"course_{c1}", f"user_{u1}"]})
check("save_selected_contexts",
      req(rails, "POST", "/api/v1/calendar_events/save_selected_contexts", "student1", sel_body),
      req(rust, "POST", "/api/v1/calendar_events/save_selected_contexts", "student1", sel_body), norm=False)
en_body = json.dumps({"mark_feature_as_seen": True, "enabled_account_calendars": [str(sub_vis)]})
check("save_enabled_account_calendars",
      req(rails, "POST", "/api/v1/calendar_events/save_enabled_account_calendars", "student1", en_body),
      req(rust, "POST", "/api/v1/calendar_events/save_enabled_account_calendars", "student1", en_body), norm=False)

# 8. AppointmentGroup create -> update -> reserve -> destroy
ag_body = json.dumps({
    "appointment_group": {
        "context_codes": [f"course_{c1}"],
        "title": "Parity AG",
        "description": "Office hours parity",
        "participants_per_appointment": 2,
        "max_appointments_per_participant": 1,
        "publish": True,
        "new_appointments": [
            ["2026-12-02T10:00:00Z", "2026-12-02T11:00:00Z"],
            ["2026-12-02T11:00:00Z", "2026-12-02T12:00:00Z"],
        ],
    }
})
a = req(rails, "POST", "/api/v1/appointment_groups", "teacher", ag_body)
b = req(rust, "POST", "/api/v1/appointment_groups", "teacher", ag_body)
ja, jb = check("create appointment_group", a, b)
rails_ag_id, rust_ag_id = ja["id"], jb["id"]
rails_slot_id = ja["new_appointments"][0]["id"]
rust_slot_id = jb["new_appointments"][0]["id"]

# Reserve slot as student2
res_body = json.dumps({"comments": "See you then"})
check("reserve slot",
      req(rails, "POST", f"/api/v1/calendar_events/{rails_slot_id}/reservations", "student2", res_body),
      req(rust, "POST", f"/api/v1/calendar_events/{rust_slot_id}/reservations", "student2", res_body))

# Duplicate reserve -> 400 error shape parity
check("reserve duplicate error",
      req(rails, "POST", f"/api/v1/calendar_events/{rails_slot_id}/reservations", "student2", res_body),
      req(rust, "POST", f"/api/v1/calendar_events/{rust_slot_id}/reservations", "student2", res_body))

# Update AG
ag_upd = json.dumps({"appointment_group": {"title": "Parity AG Updated", "location_name": "Lab 5"}})
check("update appointment_group",
      req(rails, "PUT", f"/api/v1/appointment_groups/{rails_ag_id}", "teacher", ag_upd),
      req(rust, "PUT", f"/api/v1/appointment_groups/{rust_ag_id}", "teacher", ag_upd))

# Delete AG
check("delete appointment_group",
      req(rails, "DELETE", f"/api/v1/appointment_groups/{rails_ag_id}", "teacher"),
      req(rust, "DELETE", f"/api/v1/appointment_groups/{rust_ag_id}", "teacher"))

# 9. AccountCalendar update & bulk_update
ac_upd = json.dumps({"visible": True, "auto_subscribe": True})
check("update account_calendar",
      req(rails, "PUT", f"/api/v1/account_calendars/{sub_hidden}", "admin", ac_upd),
      req(rust, "PUT", f"/api/v1/account_calendars/{sub_hidden}", "admin", ac_upd), norm=False)
bulk_body = json.dumps([
    {"id": sub_hidden, "visible": False, "auto_subscribe": False},
    {"id": sub_vis, "visible": True, "auto_subscribe": False},
])
check("bulk_update account_calendars",
      req(rails, "PUT", f"/api/v1/accounts/{root_id}/account_calendars", "admin", bulk_body),
      req(rust, "PUT", f"/api/v1/accounts/{root_id}/account_calendars", "admin", bulk_body), norm=False)

# 10. Wave 3: non-UTC time_zone_edited all_day + RRULE series create/update/destroy
tz_body = json.dumps({
    "calendar_event": {
        "context_code": f"course_{c1}",
        "title": "Budapest All Day",
        "start_at": "2026-12-04T04:00:00Z",
        "end_at": "2026-12-04T04:00:00Z",
        "all_day": True,
        "time_zone_edited": "Europe/Budapest",
    }
})
check("create non-UTC time_zone_edited all_day",
      req(rails, "POST", "/api/v1/calendar_events", "teacher", tz_body),
      req(rust, "POST", "/api/v1/calendar_events", "teacher", tz_body))

rrule_body = json.dumps({
    "calendar_event": {
        "context_code": f"course_{c1}",
        "title": "Weekly Standup",
        "start_at": "2026-12-05T10:00:00Z",
        "end_at": "2026-12-05T11:00:00Z",
        "rrule": "FREQ=DAILY;INTERVAL=1;COUNT=3",
    }
})
ra = req(rails, "POST", "/api/v1/calendar_events", "teacher", rrule_body)
rb = req(rust, "POST", "/api/v1/calendar_events", "teacher", rrule_body)
rja, rjb = check("create rrule series", ra, rb)
r_id_a, r_id_b = rja["id"], rjb["id"]

rrule_upd_one = json.dumps({"calendar_event": {"title": "Standup One Only"}})
check("update rrule series which=one",
      req(rails, "PUT", f"/api/v1/calendar_events/{r_id_a}?which=one", "teacher", rrule_upd_one),
      req(rust, "PUT", f"/api/v1/calendar_events/{r_id_b}?which=one", "teacher", rrule_upd_one))

rrule_upd_all = json.dumps({"calendar_event": {"title": "Standup All Updated"}})
check("update rrule series which=all",
      req(rails, "PUT", f"/api/v1/calendar_events/{r_id_a}?which=all", "teacher", rrule_upd_all),
      req(rust, "PUT", f"/api/v1/calendar_events/{r_id_b}?which=all", "teacher", rrule_upd_all))

check("delete rrule series which=all",
      req(rails, "DELETE", f"/api/v1/calendar_events/{r_id_a}?which=all", "teacher"),
      req(rust, "DELETE", f"/api/v1/calendar_events/{r_id_b}?which=all", "teacher"))

print(f"WRITES: {same} of {same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs else 0)
