#!/usr/bin/env python3
"""Gate 1 parity for POST/GET /api/v1/courses/:id/calendar_events/timetable.

Two identical courses: one timetabled through Rails, one through Rust. Ruby then
loads what each wrote (course settings, the enqueued builder jobs) and the two
are compared with course and section ids normalized."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 2
def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()
RAILS, RUST = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

setup = runner(r'''
Account.site_admin
root = Account.default
t = User.create!(name: "TT Teacher"); t.pseudonyms.create!(unique_id: "tt#{rand(10**8)}@example.com", account: root)
courses = 2.times.map do
  c = Course.create!(account: root, name: "TT 101", workflow_state: "available")
  c.start_at = Time.zone.parse("2016-05-06 1:00pm -0600"); c.conclude_at = Time.zone.parse("2016-05-19 9:00am -0600"); c.time_zone = "America/Denver"; c.save!
  c.enroll_teacher(t, enrollment_state: "active")
  s1 = c.course_sections.create!(name: "S1")
  s2 = c.course_sections.new(name: "S2"); s2.sis_source_id = "sis-#{c.id}"; s2.end_at = Time.zone.parse("2016-05-25 9:00am -0600"); s2.save!
  { id: c.id, s1: s1.id, s2: s2.id, sis: s2.sis_source_id }
end
Delayed::Job.delete_all
puts JSON.generate(token: t.access_tokens.create!(purpose: "gate", developer_key: DeveloperKey.default).full_token, courses: courses)
''')

def post(base, course, form, method="POST"):
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    req = urllib.request.Request(f"{base}/api/v1/courses/{course['id']}/calendar_events/timetable", data=data, method=method,
                                 headers={"Host": "127.0.0.1:3000", "X-Canvas-Test-Reset": "1", "Authorization": "Bearer " + setup["token"]})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, json.loads(r.read().decode()), rust_served(r.headers)

def norm(o, c):
    s = json.dumps(o, sort_keys=True)
    for k in ("s1", "s2"):
        s = s.replace(str(c[k]), f"<{k}>")
    return s.replace(str(c["id"]), "<course>").replace(c["sis"], "<sis>")

def stored(c):
    return runner(f'''
c = Course.find({c["id"]})
jobs = Delayed::Job.where("handler LIKE ?", "%Courses::TimetableEventBuilder%").order(:id).select {{ |j| j.payload_object.object.course.id == c.id }}
# the same instants: Rails passes TimeWithZone in the course zone, Rust UTC Times
utc = ->(v) {{ v.respond_to?(:utc) ? v.utc.iso8601 : v }}
out = {{ data: c.timetable_data, jobs: jobs.map {{ |j| o = j.payload_object; {{ context: o.object.event_context.asset_string, args: o.args.map {{ |l| l.map {{ |h| h.transform_values(&utc) }} }}, tag: j.tag, queue: j.queue, priority: j.priority, strand: j.strand }} }} }}
jobs.each(&:destroy)
puts JSON.generate(out)
''')

ok = total = 0
def compare(label, form, extra=None):
    global ok, total
    total += 1
    ca, cb = setup["courses"]
    fa, fb = form(ca), form(cb)
    (sa, ja, _), (sb, jb, rust) = post(RAILS, ca, fa), post(RUST, cb, fb)
    errs = []
    if sa != sb: errs.append(f"status {sa} vs {sb}")
    if norm(ja, ca) != norm(jb, cb): errs.append(f"body {ja} vs {jb}")
    if not rust: errs.append("expected rust")
    if sa == 200:
        da, db = stored(ca), stored(cb)
        if norm(da, ca) != norm(db, cb): errs.append(f"stored\n  rails={norm(da, ca)[:700]}\n  rust ={norm(db, cb)[:700]}")
        (ga, gja, _), (gb, gjb, grust) = post(RAILS, ca, None, "GET"), post(RUST, cb, None, "GET")
        if (ga, norm(gja, ca)) != (gb, norm(gjb, cb)) or not grust: errs.append(f"GET {gja} vs {gjb} (rust={grust})")
    ok += not errs
    print(("same " if not errs else "DIFF ") + label + ("" if not errs else ": " + "; ".join(errs)))

compare("invalid options", lambda c: {"timetables[all][][weekdays]": "moonday", "timetables[all][][start_time]": "not a real time", "timetables[all][][end_time]": "this either"})
compare("course-level events", lambda c: {"timetables[all][][weekdays]": "monday, thursday", "timetables[all][][start_time]": "2:00 pm", "timetables[all][][end_time]": "3:30 pm", "timetables[all][][location_name]": "best place evr"})
compare("section-level events", lambda c: [(f"timetables[{c['s1']}][][weekdays]", "Mon"), (f"timetables[{c['s1']}][][start_time]", "2:00 pm"), (f"timetables[{c['s1']}][][end_time]", "3:30 pm"),
                                          (f"timetables[sis_section_id:{c['sis']}][][weekdays]", "Thu"), (f"timetables[sis_section_id:{c['sis']}][][start_time]", "3:30 pm"), (f"timetables[sis_section_id:{c['sis']}][][end_time]", "4:30 pm")])
compare("24h times and short days", lambda c: {"timetables[all][][weekdays]": "m,W ,f", "timetables[all][][start_time]": "09:15", "timetables[all][][end_time]": "10:00"})
compare("unknown section", lambda c: {"timetables[999999][][weekdays]": "Mon", "timetables[999999][][start_time]": "2:00 pm", "timetables[999999][][end_time]": "3:00 pm"})
print(f"\nSUMMARY: {ok}/{total} same")
sys.exit(0 if ok == total else 1)
