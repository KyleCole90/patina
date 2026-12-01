#!/usr/bin/env python3
"""Gate 1 for the pass 4 tail: courses_for_user with course_progress (the
module evaluation), courses#create with syllabus_body, root_account_id=self,
courses/:id/users/sis_user_id:X and self, a Rails time zone name on update,
and the confirm_action / prior_users 401 pages. Paired setups where a request
writes; compares status, body (ids normalized) and the rows written."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 9
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(RC)}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

def setup():
    return runner(r'''
Account.site_admin
root = Account.default
mk = ->(n, sis = nil) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root, sis_user_id: sis); u }
admin = mk.("Tail Admin"); root.account_users.create!(user: admin)
t = mk.("Tail Teacher"); s = mk.("Tail Student", "tail-sis-#{rand(10**8)}"); o = mk.("Tail Outsider")
c = Course.create!(account: root, name: "Tail 101", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
mod = c.context_modules.create!(name: "M1")
a = c.assignments.create!(title: "Req hw", submission_types: "online_text_entry", workflow_state: "published")
p = c.wiki_pages.create!(title: "Req page")
ta = mod.add_item(id: a.id, type: "assignment"); tp = mod.add_item(id: p.id, type: "wiki_page")
mod.completion_requirements = { ta.id => { type: "must_submit" }, tp.id => { type: "must_view" } }
mod.require_sequential_progress = true
mod.publish; mod.save!
a.submit_homework(s, submission_type: "online_text_entry", body: "x")
secB = c.course_sections.create!(name: "B"); s2 = mk.("Tail Student B"); c.enroll_student(s2, enrollment_state: "active", section: secB)
da = c.assignments.create!(title: "DA hw", due_at: 3.days.from_now.change(usec: 0), workflow_state: "published")
da.assignment_overrides.create!(set: secB, due_at: 5.days.from_now.change(usec: 0), due_at_overridden: true)
only = c.assignments.create!(title: "Only B", due_at: 2.days.from_now.change(usec: 0), only_visible_to_overrides: true, workflow_state: "published")
only.assignment_overrides.create!(set: secB, due_at: 4.days.from_now.change(usec: 0), due_at_overridden: true)
tool = c.context_external_tools.create!(name: "Hidden Tool", consumer_key: "k", shared_secret: "s", url: "http://example.com/launch",
  course_navigation: { enabled: true, default: "disabled", text: "Hidden Tool" })
c2 = Course.create!(account: root, name: "Tail no modules", workflow_state: "available"); c2.enroll_student(s, enrollment_state: "active")
term = root.enrollment_terms.create!(name: "Spring <Term>")
c3 = Course.create!(account: root, name: "Tail termed", workflow_state: "available", enrollment_term: term); c3.enroll_student(s, enrollment_state: "active")
c4 = Course.create!(account: root, name: "Tail unpublished", workflow_state: "claimed"); c4.enroll_student(s, enrollment_state: "active")
c.groups.create!(name: "Group <A>").add_user(s, "accepted")
c3.groups.create!(name: "Group termed").add_user(s, "accepted")
c4.groups.create!(name: "Hidden group").add_user(s, "accepted")
root.groups.create!(name: "Account group").add_user(s, "accepted")
puts JSON.generate(root: root.id, course: c.id, course2: c2.id, admin: admin.pseudonyms.first.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id,
  student_id: s.id, sis: s.pseudonyms.first.sis_user_id, outsider: o.pseudonyms.first.id, mod: mod.id)
''')

def req(base, ids, who, method, path, body=None, ctype="application/x-www-form-urlencoded", accept="application/json"):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids[who])}
    data = None
    if body is not None:
        data = body.encode(); h["Content-Type"] = ctype
    class NR(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try:
        r = urllib.request.build_opener(NR).open(urllib.request.Request(base + path.format(**ids), data=data, headers=h, method=method))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def norm(body, ids):
    body = re.sub(r'"(created_at|updated_at|start_at|uuid|id|course_id|enrollment_term_id|root_account_id|account_id|user_id|sis_import_id|calendar|ics|completed_at)"\s*:\s*("[^"]*"|\d+|\{[^}]*\})', r'"\1":<x>', body)
    for k in ("course", "course2", "student_id", "mod"):
        body = re.sub(rf"(?<!\d){ids[k]}(?!\d)", f"<{k}>", body)
    body = re.sub(r"/items/\d+", "/items/<tag>", body)
    body = re.sub(r'"(sis_user_id|login_id)":"[^"]*"', r'"\1":<x>', body)
    body = re.sub(r"context_external_tool_\d+", "context_external_tool_<t>", body)
    body = re.sub(r"external_tools/\d+", "external_tools/<t>", body)
    body = re.sub(r'"\d+":\{"due_at"', '"<s>":{"due_at"', body)
    # paired setups: assignment ids and the seconds of relative due dates differ
    body = re.sub(r'"\d+":\{"<', '"<a>":{"<', body)
    body = re.sub(r'(\d\d:\d\d):\d\dZ', r'\1:<ss>Z', body)
    body = re.sub(r"id=\d+(\\u0026|&)launch_type", r"id=<t>\1launch_type", body)
    body = re.sub(r'(authenticity_token"?\s*(?:value=|:)\s*)"[^"]*"', r'\1"<csrf>"', body)
    return body

def rows(ids):
    return runner(f'''
p = ContextModuleProgression.where(context_module_id: {ids["mod"]}).map {{ |x| [x.workflow_state, x.requirements_met.map {{ |r| r[:type] }}.sort, x.current_position] }}
puts JSON.generate(p)
''')

def body_html(b):
    t = re.search(r'<table\s+id="my_groups_table".*?</table>', b, re.S)
    if t:
        # `current_groups` has no ORDER BY: rows compared as a set
        rows = sorted(re.sub(r"/groups/\d+", "/groups/<g>", re.sub(r"\s+", " ", r)) for r in re.findall(r"<tr>.*?</tr>", t.group(0), re.S))
        return rows
    m = re.search(r'<div id="content".*?</div>\s*</div>', b, re.S)
    return re.sub(r"\s+", " ", m.group(0)) if m else b[:300]

CASES = [
    ("courses_for_user course_progress", "admin", "GET", "/api/v1/users/{student_id}/courses?include[]=course_progress", None, True),
    ("courses_for_user course_progress self", "student", "GET", "/api/v1/users/self/courses?include[]=course_progress", None, True),
    ("courses root_account_id=self", "student", "GET", "/api/v1/courses?root_account_id=self", None, True),
    ("course user sis", "teacher", "GET", "/api/v1/courses/{course}/users/sis_user_id:{sis}", None, True),
    ("course user self", "student", "GET", "/api/v1/courses/{course}/users/self", None, True),
    ("course user sis missing", "teacher", "GET", "/api/v1/courses/{course}/users/sis_user_id:nobody", None, True),
    ("update rails time zone", "teacher", "PUT", "/api/v1/courses/{course}", "course[time_zone]=Mountain+Time+(US+%26+Canada)", True),
    ("update bogus time zone", "teacher", "PUT", "/api/v1/courses/{course}", "course[time_zone]=Not+A+Zone", True),
    ("confirm_action outsider", "outsider", "GET", "/courses/{course}/confirm_action", None, True),
    ("prior_users student", "student", "GET", "/courses/{course}/users/prior", None, True),
    ("effective_due_dates overrides", "teacher", "GET", "/api/v1/courses/{course}/effective_due_dates", None, True),
    ("update_settings color name", "teacher", "PUT", "/api/v1/courses/{course}/settings", "course_color=%23AABBCC&friendly_name=drama&hide_final_grades=true", True),
    ("tabs hidden tool teacher", "teacher", "GET", "/api/v1/courses/{course}/tabs", None, True),
    ("tabs hidden tool student", "student", "GET", "/api/v1/courses/{course}/tabs", None, True),
    ("show outsider", "outsider", "GET", "/courses/{course}", None, True),
    ("courses index groups", "student", "GET", "/courses", None, True),
    ("create with syllabus", "admin", "POST", "/api/v1/accounts/{root}/courses", "course[name]=Syl+101&course[syllabus_body]=%3Cp%3EHello+%3Cb%3Eworld%3C%2Fb%3E%3Cscript%3Ex()%3C%2Fscript%3E%3C%2Fp%3E", True),
]
ok = total = 0
for name, who, method, path, body, expect_rust in CASES:
    a, b = setup(), setup()
    html = path.startswith("/courses") and not path.startswith("/api")
    acc = "text/html" if html else "application/json"
    (sa, ba, _), (sb, bb, rust) = req(RAILS, a, who, method, path, body, accept=acc), req(RUST, b, who, method, path, body, accept=acc)
    na, nb = (body_html(ba), body_html(bb)) if html else (norm(ba, a), norm(bb, b))
    ra, rb = rows(a), rows(b)
    extra = []
    if name == "create with syllabus":
        q = lambda ids: runner(f'''
c = Course.where(name: "Syl 101").order(:id).last
au = Auditors::ActiveRecord::CourseRecord.where(course_id: c.id).order(:id).last
puts JSON.generate([c.syllabus_body, c.settings.keys, c.settings[:syllabus_updated_at].present?, au && JSON.parse(au.data).keys, au && JSON.parse(au.data)["syllabus_body"], c.versions.count])
''')
        extra = [("syllabus", q(a) == q(b), q(a), q(b))]
    if name.startswith("update_settings"):
        q = lambda ids: runner(f'''c = Course.find({ids["course"]}); au = Auditors::ActiveRecord::CourseRecord.where(course_id: c.id).order(:id).last
puts JSON.generate([c.settings, au && au.data])''')
        extra = [("settings", q(a) == q(b), q(a), q(b))]
    elif name.startswith("update"):
        q = lambda ids: runner(f'''c = Course.find({ids["course"]}); puts JSON.generate([c.read_attribute(:time_zone), c.time_zone&.tzinfo&.name])''')
        extra = [("tz", q(a) == q(b), q(a), q(b))]
    checks = [("status", sa == sb), ("body", na == nb), ("rows", ra == rb), ("served", rust == expect_rust)] + [(n, g) for n, g, _, _ in extra]
    for _, g in checks:
        total += 1; ok += g
    bad = [n for n, g in checks if not g]
    print(("same " if not bad else "DIFF ") + f"{name} ({'rust' if rust else 'fallback'}) {sa} {bad}")
    if bad:
        print("  rails", sa, na[:900], ra, [e[2] for e in extra], "\n  rust ", sb, nb[:900], rb, [e[3] for e in extra])
print(f"{ok}/{total}")
