#!/usr/bin/env python3
"""Gate 1 parity for calendar events with a web conference (include web_conference):
GET /api/v1/calendar_events/:id and the course's calendar_events index."""
import json, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000"
RUST = None if "--rails" in sys.argv else f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

s = runner(r'''
Account.site_admin
root = Account.default
PluginSetting.create!(name: "big_blue_button", settings: { key: "value" }) unless PluginSetting.where(name: "big_blue_button").exists?
tok = ->(u) { u.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token }
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("WC Teacher"); st = mk.("WC Student"); out = mk.("WC Outsider")
c = Course.create!(account: root, name: "WC 101", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(st, enrollment_state: "active"); c.enroll_student(out, enrollment_state: "active")
conf = WebConference.create!(context: c, user: t, conference_type: "BigBlueButton", title: "Office hours", duration: 60)
conf.add_invitee(st)
e = c.calendar_events.create!(title: "with conf", start_at: Time.utc(2040, 1, 1, 12), end_at: Time.utc(2040, 1, 1, 13), web_conference: conf)
lr = WebConference.create!(context: c, user: t, conference_type: "BigBlueButton", title: "Long one")
e2 = c.calendar_events.create!(title: "long conf", start_at: Time.utc(2040, 1, 2, 12), end_at: Time.utc(2040, 1, 2, 13), web_conference: lr)
puts JSON.generate(t: tok.(t), st: tok.(st), out: tok.(out), e: e.id, e2: e2.id, c: c.id)
''')

def get(base, path, who):
    req = urllib.request.Request(base + path, headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + s[who]})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def norm(t):
    # web_conference user, invitee and attendee ids are plucked without ORDER BY: compared as sets
    v = json.loads(t)
    for e in v if isinstance(v, list) else [v]:
        wc = e.get("web_conference") if isinstance(e, dict) else None
        if wc:
            for k in ("users", "invitees", "attendees"):
                wc[k] = sorted(wc[k])
    return v

idx = f"/api/v1/calendar_events?context_codes[]=course_{s['c']}&start_date=2039-12-01&end_date=2040-02-01&include[]=web_conference"
ok = total = 0
for label, path, who in [("show teacher", f"/api/v1/calendar_events/{s['e']}", "t"), ("show invitee", f"/api/v1/calendar_events/{s['e']}", "st"),
                         ("show not invited", f"/api/v1/calendar_events/{s['e']}", "out"), ("show long running", f"/api/v1/calendar_events/{s['e2']}", "t"),
                         ("index teacher", idx, "t"), ("index student", idx, "st")]:
    total += 1
    sa, ba, _ = get(RAILS, path, who)
    if RUST is None:
        print(label, sa, ba[:3000]); continue
    sb, bb, rust = get(RUST, path, who)
    same = sa == sb and norm(ba) == norm(bb) and rust
    ok += same
    print(("same " if same else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {sb})" + ("" if same else f"\n  rails={ba[:1500]}\n  rust ={bb[:1500]}"))
print(f"{ok}/{total} same")
