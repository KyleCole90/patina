#!/usr/bin/env python3
"""Gate 1 parity for POST /api/v1/calendar_events with BYSETPOS rrules: response
status and body, and the series each side stores (start/end times, rrule)."""
import json, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

s = runner(r'''
Account.site_admin
root = Account.default
t = User.create!(name: "RR Teacher"); t.pseudonyms.create!(unique_id: "rr#{rand(10**8)}@example.com", account: root)
cs = 2.times.map { c = Course.create!(account: root, name: "RR", workflow_state: "available"); c.enroll_teacher(t, enrollment_state: "active"); c.id }
puts JSON.generate(token: t.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token, courses: cs)
''')

def post(base, cid, rrule, start):
    form = {"calendar_event[context_code]": f"course_{cid}", "calendar_event[title]": "series", "calendar_event[start_at]": start,
            "calendar_event[end_at]": start.replace("T15", "T16"), "calendar_event[rrule]": rrule, "calendar_event[time_zone_edited]": "America/Denver"}
    req = urllib.request.Request(f"{base}/api/v1/calendar_events", data=urllib.parse.urlencode(form).encode(), method="POST",
                                 headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + s["token"]})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def stored(cid):
    return runner(f'evs = CalendarEvent.where(context_type: "Course", context_id: {cid}).order(:start_at, :id); out = evs.map {{ |e| [e.start_at.iso8601, e.end_at.iso8601, e.rrule, e.series_head, e.workflow_state] }}; evs.delete_all; puts JSON.generate(out)')

def norm(body, cid):
    j = json.loads(body)
    items = j if isinstance(j, list) else [j]
    keep = ("start_at", "end_at", "rrule", "series_natural_language", "series_head", "title", "errors", "message")
    return [{k: v for k, v in (i.items() if isinstance(i, dict) else []) if k in keep} for i in items] if isinstance(j, (list, dict)) else j

ok = total = 0
for rrule, start in [
    ("FREQ=MONTHLY;BYSETPOS=2;BYDAY=TU;INTERVAL=1;COUNT=5", "2040-01-10T15:00:00Z"),
    ("FREQ=MONTHLY;BYSETPOS=-1;BYDAY=FR;INTERVAL=1;COUNT=4", "2040-01-27T15:00:00Z"),
    ("FREQ=MONTHLY;BYSETPOS=1;BYDAY=MO;INTERVAL=2;UNTIL=20401231T000000Z", "2040-01-02T15:00:00Z"),
    ("FREQ=YEARLY;INTERVAL=1;BYDAY=TH;BYMONTH=11;BYSETPOS=4;COUNT=3", "2040-11-22T15:00:00Z"),
    ("FREQ=MONTHLY;BYSETPOS=3;BYDAY=WE;INTERVAL=1;COUNT=3", "2040-01-05T15:00:00Z"),
]:
    total += 1
    a, b = s["courses"]
    sa, ba, _ = post(RAILS, a, rrule, start)
    sb, bb, rust = post(RUST, b, rrule, start)
    da, db = stored(a), stored(b)
    errs = []
    if sa != sb: errs.append(f"status {sa} vs {sb}")
    if not rust: errs.append("expected rust")
    if norm(ba, a) != norm(bb, b): errs.append(f"body {norm(ba, a)} vs {norm(bb, b)}")
    if da != db: errs.append(f"stored {da} vs {db}")
    ok += not errs
    print(("same " if not errs else "DIFF ") + rrule + ("" if not errs else ": " + "; ".join(errs)[:1500]))
print(f"{ok}/{total} same")
