#!/usr/bin/env python3
"""Gate 1 parity for POST /api/v1/calendar_events/:id/reservations[/:participant_id]
on group appointment groups. Two identical setups (one per server); ids from
each setup and the new reservation ids are masked before comparing."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

setups = runner(r'''
Account.site_admin
root = Account.default
tok = ->(u) { u.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token }
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
out = 2.times.map do
  t = mk.("Res Teacher"); s1 = mk.("Res Student One"); s2 = mk.("Res Student Two"); s3 = mk.("Res Loner")
  c = Course.create!(account: root, name: "Res 101", workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active")
  [s1, s2, s3].each { |s| c.enroll_student(s, enrollment_state: "active") }
  cat = c.group_categories.create!(name: "Project Groups")
  g1 = c.groups.create!(name: "Group One", group_category: cat); g1.add_user(s1, "accepted")
  g2 = c.groups.create!(name: "Group Two", group_category: cat); g2.add_user(s2, "accepted")
  ag = AppointmentGroup.create!(title: "Group slots", contexts: [c], sub_context_codes: [cat.asset_string],
         new_appointments: [[Time.utc(2040, 1, 1, 12), Time.utc(2040, 1, 1, 13)], [Time.utc(2040, 1, 2, 12), Time.utc(2040, 1, 2, 13)]],
         participants_per_appointment: 1)
  ag.publish!
  slots = ag.appointments.order(:start_at).pluck(:id)
  { t: tok.(t), s1: tok.(s1), s2: tok.(s2), s3: tok.(s3), ids: { course: c.id, cat: cat.id, g1: g1.id, g2: g2.id, ag: ag.id, slot1: slots[0], slot2: slots[1],
    t: t.id, s1: s1.id, s2: s2.id, s3: s3.id } }
end
puts JSON.generate(out)
''')

def post(base, st, who, path, form=None):
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(form or {}).encode(), method="POST",
                                 headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + st[who]})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def norm(body, st):
    s = body
    for k, v in sorted(st["ids"].items(), key=lambda kv: -len(str(kv[1]))):
        s = re.sub(rf"(?<!\d){v}(?!\d)", f"<{k}>", s)
    s = re.sub(r'"id":\d+', '"id":<new>', s)
    s = re.sub(r'calendar_events/\d+', 'calendar_events/<new>', s)
    s = re.sub(r'event_id=\d+', 'event_id=<new>', s)
    s = re.sub(r'"(created_at|updated_at)":"[^"]+"', r'"\1":"<t>"', s)
    try:
        return json.loads(s)
    except ValueError:
        return s

def stored(st):
    return runner(f'''ag = AppointmentGroup.find({st["ids"]["ag"]})
puts JSON.generate(ag.appointments.order(:start_at).map {{ |a| [a.workflow_state, a.child_events.order(:id).map {{ |e| [e.context_code, e.workflow_state, e.effective_context_code, e.comments, e.user_id == {st["ids"]["t"]} ? "t" : (e.user_id == {st["ids"]["s1"]} ? "s1" : e.user_id)] }}] }})''')

ok = total = 0
def check(label, who, slot, suffix="", form=None, expect_rust=True):
    global ok, total
    total += 1
    a, b = setups
    sa, ba, _ = post(RAILS, a, who, f"/api/v1/calendar_events/{a['ids'][slot]}/reservations{suffix(a) if suffix else ''}", form)
    sb, bb, rust = post(RUST, b, who, f"/api/v1/calendar_events/{b['ids'][slot]}/reservations{suffix(b) if suffix else ''}", form)
    errs = []
    if sa != sb: errs.append(f"status {sa} vs {sb}")
    if rust != expect_rust: errs.append(f"rust={rust}")
    na, nb = norm(ba, a), norm(bb, b)
    if na != nb: errs.append(f"body\n  rails={json.dumps(na, sort_keys=True)[:1500]}\n  rust ={json.dumps(nb, sort_keys=True)[:1500]}")
    da, db = stored(a), stored(b)
    if norm(json.dumps(da), a) != norm(json.dumps(db), b): errs.append(f"stored {da} vs {db}")
    ok += not errs
    print(("same " if not errs else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {sb})" + ("" if not errs else ": " + "; ".join(errs)))

check("student reserves for own group", "s1", "slot1", form={"comments": "see you"})
check("group already met limit", "s1", "slot2")
check("loner has no group", "s3", "slot2")
check("student names other group", "s2", "slot2", suffix=lambda st: f"/{st['ids']['g1']}")
check("teacher reserves for group two", "t", "slot2", suffix=lambda st: f"/{st['ids']['g2']}")
check("slot full", "s1", "slot2", form={"cancel_existing": "1"})
print(f"{ok}/{total} same")
