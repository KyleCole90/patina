#!/usr/bin/env python3
"""Gate 1 parity for GET /courses/:id/calendar_events/:id (HTML show page):
normalized full HTML, redirect for ?calendar=1, and the logged asset access."""
import difflib, json, re, subprocess, sys, urllib.error, urllib.request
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
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("Show Teacher"); st = mk.("Show Student")
c = Course.create!(account: root, name: "Show 101", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(st, enrollment_state: "active")
e1 = c.calendar_events.create!(title: "future <event>", start_at: Time.utc(2040, 3, 5, 15), end_at: Time.utc(2040, 3, 5, 16, 30))
e2 = c.calendar_events.create!(title: "same time", description: "plain words", start_at: Time.utc(2040, 3, 6, 15), end_at: Time.utc(2040, 3, 6, 15))
e3 = c.calendar_events.create!(title: "all day", start_at: Time.utc(2040, 3, 7), end_at: Time.utc(2040, 3, 7), all_day: true, all_day_date: Date.new(2040, 3, 7))
e4 = c.calendar_events.create!(title: "untimed")
e5 = c.calendar_events.create!(title: "html", description: "<p>hi</p>", start_at: Time.utc(2040, 3, 8, 15))
puts JSON.generate(course: c.id, t: t.pseudonyms.first.id, st: st.pseudonyms.first.id, tid: t.id, sid: st.id, events: [e1.id, e2.id, e3.id, e4.id, e5.id])
''')

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
OPENER = urllib.request.build_opener(NoRedirect)

def get(base, path, who):
    req = urllib.request.Request(base + path, headers={"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[who])})
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    h = {k.lower(): v for k, v in r.headers.items()}
    return r.status, h, r.read().decode("utf-8", "replace"), rust_served(h)

def norm(t):
    t = t.replace("&#x2f;", "/")
    t = re.sub(r"\s+", " ", t)
    t = re.sub(r">\s*<", ">\n<", t).strip()
    for pat, rep in [(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="X"'), (r'csrf-token" content="[^"]+"', 'csrf-token" content="X"'),
                     (r'nonce="[^"]+"', 'nonce="X"'), (r'"nonce":"[^"]+"', '"nonce":"X"'), (r'"(SESSION_TIMEOUT|TIMEZONE_OFFSET|DEEP_LINKING_POST_MESSAGE_ORIGIN)":[^,]+,', '')]:
        t = re.sub(pat, rep, t)
    return t

def access(uid, eid):
    return runner(f'a = AssetUserAccess.where(user_id: {uid}, asset_code: "calendar_event_{eid}").order(:id).map {{ |x| x.attributes.except("id", "created_at", "updated_at", "last_access") }}; AssetUserAccess.where(user_id: {uid}, asset_code: "calendar_event_{eid}").delete_all; puts JSON.generate(a)')

ok = total = 0
def check(label, path, who, eid, uid, expect_rust=True):
    global ok, total
    total += 1
    sa, ha, ba, _ = get(RAILS, path, who); aa = access(uid, eid)
    sb, hb, bb, rust = get(RUST, path, who); ab = access(uid, eid)
    errs = []
    if sa != sb: errs.append(f"status {sa} vs {sb}")
    if ha.get("location") != hb.get("location"): errs.append(f"location {ha.get('location')} vs {hb.get('location')}")
    if rust != expect_rust: errs.append(f"rust={rust}")
    if sa == 200 and norm(ba) != norm(bb):
        errs.append("html:\n" + "\n".join(list(difflib.unified_diff(norm(ba).splitlines(), norm(bb).splitlines(), lineterm="", n=1))[:40]))
    if aa != ab: errs.append(f"access {aa} vs {ab}")
    ok += not errs
    print(("same " if not errs else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {sb})" + ("" if not errs else ": " + "; ".join(errs)))

C = s["course"]; E = s["events"]
for i, lab in enumerate(["ranged", "same time", "all day", "untimed"]):
    check(f"student {lab}", f"/courses/{C}/calendar_events/{E[i]}", "st", E[i], s["sid"])
check("teacher ranged", f"/courses/{C}/calendar_events/{E[0]}", "t", E[0], s["tid"])
check("teacher same time", f"/courses/{C}/calendar_events/{E[1]}", "t", E[1], s["tid"])
check("teacher return_to calendar", f"/courses/{C}/calendar_events/{E[0]}?return_to=http%3A%2F%2Fwww.example.com%2Fcalendar%23view_name%3Dmonth%26view_start%3D2040-03-05", "t", E[0], s["tid"])
check("student return_to elsewhere", f"/courses/{C}/calendar_events/{E[1]}?return_to=%2Fcourses", "st", E[1], s["sid"])
check("calendar=1 redirect", f"/courses/{C}/calendar_events/{E[0]}?calendar=1", "st", E[0], s["sid"])
check("html description falls back", f"/courses/{C}/calendar_events/{E[4]}", "st", E[4], s["sid"], expect_rust=False)
print(f"{ok}/{total} same")
