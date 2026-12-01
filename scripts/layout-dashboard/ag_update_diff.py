#!/usr/bin/env python3
"""Gate 1 parity for PUT /api/v1/appointment_groups/:id adding contexts: response,
stored contexts and sub contexts, and every slot's effective_context_code."""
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
t = User.create!(name: "AGX Teacher"); t.pseudonyms.create!(unique_id: "agx#{rand(10**8)}@example.com", account: root)
tok = t.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token
out = 2.times.map do
  c1 = Course.create!(account: root, name: "AGX 1", workflow_state: "available"); c2 = Course.create!(account: root, name: "AGX 2", workflow_state: "available")
  [c1, c2].each { |c| c.enroll_teacher(t, enrollment_state: "active") }
  s2 = c2.course_sections.create!(name: "AGX 2 extra")
  ag = AppointmentGroup.create!(title: "AGX", contexts: [c1], new_appointments: [[Time.utc(2040, 1, 1, 12), Time.utc(2040, 1, 1, 13)]])
  gcat = c1.group_categories.create!(name: "AGX cats")
  agg = AppointmentGroup.create!(title: "AGX groups", contexts: [c1], sub_context_codes: [gcat.asset_string], new_appointments: [[Time.utc(2040, 1, 3, 12), Time.utc(2040, 1, 3, 13)]])
  { ids: { c1: c1.id, c2: c2.id, s2: s2.id, c2default: c2.default_section.id, ag: ag.id, agg: agg.id, gcat: gcat.id } }
end
puts JSON.generate(token: tok, setups: out)
''')
TOK = setups["token"]

def put(base, st, ag, form):
    req = urllib.request.Request(f"{base}/api/v1/appointment_groups/{st['ids'][ag]}", data=urllib.parse.urlencode(form(st["ids"]), doseq=True).encode(), method="PUT",
                                 headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + TOK})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def norm(text, st):
    for k, v in sorted(st["ids"].items(), key=lambda kv: -len(str(kv[1]))):
        text = re.sub(rf"(?<!\d){v}(?!\d)", f"<{k}>", text)
    text = re.sub(r'"id":\d+', '"id":<n>', text)
    text = re.sub(r'calendar_events/\d+|event_id=\d+', '<ev>', text)
    text = re.sub(r'"(created_at|updated_at)":"[^"]+"', r'"\1":"<t>"', text)
    return text

def stored(st, ag):
    return json.dumps(runner(f'''g = AppointmentGroup.find({st["ids"][ag]})
puts JSON.generate(ctx: g.appointment_group_contexts.order(:id).map(&:context_code), subs: g.appointment_group_sub_contexts.order(:id).map(&:sub_context_code),
  slots: g.appointments.order(:id).map {{ |a| [a.effective_context_code, a.root_account_id] }})'''))

ok = total = 0
def check(label, ag, form, expect_rust=True):
    global ok, total
    total += 1
    a, b = setups["setups"]
    sa, ba, _ = put(RAILS, a, ag, form)
    sb, bb, rust = put(RUST, b, ag, form)
    errs = []
    if sa != sb: errs.append(f"status {sa} vs {sb}")
    if rust != expect_rust: errs.append(f"rust={rust}")
    if norm(ba, a) != norm(bb, b): errs.append(f"body\n  rails={norm(ba, a)[:1200]}\n  rust ={norm(bb, b)[:1200]}")
    da, db = norm(stored(a, ag), a), norm(stored(b, ag), b)
    if da != db: errs.append(f"stored {da} vs {db}")
    ok += not errs
    print(("same " if not errs else "DIFF ") + f"{label} ({'rust' if rust else 'fallback'}, {sb}) {db}" + ("" if not errs else ": " + "; ".join(errs)))

check("add a course", "ag", lambda i: {"appointment_group[context_codes][]": [f"course_{i['c1']}", f"course_{i['c2']}"], "appointment_group[title]": "AGX renamed"})
check("only context codes is a 400", "ag", lambda i: {"appointment_group[context_codes][]": [f"course_{i['c1']}", f"course_{i['c2']}"]})
check("same courses again", "ag", lambda i: {"appointment_group[context_codes][]": [f"course_{i['c1']}", f"course_{i['c2']}"], "appointment_group[title]": "again"})
check("old course sections ignored", "ag", lambda i: {"appointment_group[sub_context_codes][]": [f"course_section_{i['c2default']}"]})
check("group category keeps one course", "agg", lambda i: {"appointment_group[context_codes][]": [f"course_{i['c1']}", f"course_{i['c2']}"], "appointment_group[title]": "g"})
check("missing course dropped", "agg", lambda i: {"appointment_group[context_codes][]": [f"course_{i['c1']}", "course_999999999"], "appointment_group[description]": "d"})
print(f"{ok}/{total} same")
