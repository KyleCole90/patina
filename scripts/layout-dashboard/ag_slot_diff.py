#!/usr/bin/env python3
"""Gate 1 parity for PUT /api/v1/calendar_events/:id on appointment slots (the
calendar's EditApptCalendarEventDialog): response, the slot, its reservation."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.PIPE, text=True)
    return json.loads(out.strip().splitlines()[-1])

S = runner(r'''
Account.site_admin
root = Account.default
t = User.create!(name: "Slot Teacher"); t.pseudonyms.create!(unique_id: "slot#{rand(10**8)}@example.com", account: root)
tok = t.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token
out = 2.times.map do
  st = User.create!(name: "Slot Student")
  c = Course.create!(account: root, name: "Slot 101", workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(st, enrollment_state: "active")
  ag = AppointmentGroup.create!(title: "Slots", contexts: [c], participants_per_appointment: 3,
         new_appointments: [[Time.utc(2040, 1, 1, 12), Time.utc(2040, 1, 1, 13)], [Time.utc(2040, 1, 2, 12), Time.utc(2040, 1, 2, 13)]])
  ag.publish!
  a1, a2 = ag.appointments.order(:start_at).to_a
  r = a1.reserve_for(st, st)
  { ids: { c: c.id, ag: ag.id, a1: a1.id, a2: a2.id, r: r.id, st: st.id, t: t.id } }
end
puts JSON.generate(token: tok, setups: out)
''')

def put(base, st, slot, form):
    req = urllib.request.Request(f"{base}/api/v1/calendar_events/{st['ids'][slot]}", data=urllib.parse.urlencode(form).encode(), method="PUT",
                                 headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + S["token"]})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def norm(text, st):
    for k, v in sorted(st["ids"].items(), key=lambda kv: -len(str(kv[1]))):
        text = re.sub(rf"(?<!\d){v}(?!\d)", f"<{k}>", text)
    return re.sub(r'"(created_at|updated_at)":"[^"]+"', r'"\1":"<t>"', text)

def stored(st):
    i = st["ids"]
    return json.dumps(runner(f'''puts JSON.generate(CalendarEvent.where(id: [{i["a1"]}, {i["a2"]}, {i["r"]}]).order(:id).map {{ |e| e.attributes.slice("description", "title", "participants_per_appointment", "override_participants_per_appointment", "effective_context_code", "workflow_state", "user_id", "start_at", "end_at").transform_values {{ |v| v.respond_to?(:iso8601) ? v.iso8601 : v }} }} + [AppointmentGroup.find({i["ag"]}).updated_at > 1.minute.ago])'''))

ok = total = 0
def check(label, slot, form, expect_rust=True):
    global ok, total
    total += 1
    a, b = S["setups"]
    sa, ba, _ = put(RAILS, a, slot, form)
    sb, bb, rust = put(RUST, b, slot, form)
    errs = []
    if sa != sb: errs.append(f"status {sa} vs {sb}")
    if rust != expect_rust: errs.append(f"rust={rust}")
    if norm(ba, a) != norm(bb, b): errs.append(f"body\n  rails={norm(ba, a)[:1500]}\n  rust ={norm(bb, b)[:1500]}")
    da, db = norm(stored(a), a), norm(stored(b), b)
    if da != db: errs.append(f"stored\n  rails={da}\n  rust ={db}")
    ok += not errs
    print(("same " if not errs else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {sb})" + ("" if not errs else ": " + "; ".join(errs)))

check("description and limit", "a1", {"calendar_event[description]": "description...", "calendar_event[participants_per_appointment]": "2"})
check("limit back to the group's", "a1", {"calendar_event[description]": "description...", "calendar_event[participants_per_appointment]": "3"})
check("blank limit", "a2", {"calendar_event[description]": "", "calendar_event[participants_per_appointment]": ""})
check("title change falls back", "a2", {"calendar_event[title]": "nope"}, expect_rust=False)
print(f"{ok}/{total} same")
