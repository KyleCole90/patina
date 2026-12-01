#!/usr/bin/env python3
"""Gate 1 for pass 5: custom course roles on the settings page, K-5
course_subject_tabs in the tabs API, external tool tabs on the settings page
(K-5 and classic), and offer with creation_pending / invited enrollments.
Paired setups where a request writes; ids normalized."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 9
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(RC)}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    r = subprocess.run(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], capture_output=True, text=True)
    if r.returncode:
        sys.exit("runner failed:\n" + "\n".join(l for l in r.stderr.splitlines() if "DEPRECATION" not in l)[:1500])
    out = r.stdout
    return json.loads(out.strip().splitlines()[-1])

def setup(kind):
    return runner(f'''
Account.site_admin
root = Account.default
kind = "{kind}"
mk = ->(n) {{ u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{{n.parameterize}}#{{rand(10**8)}}@example.com", account: root); u }}
sub = root.sub_accounts.create!(name: "P5 Sub")
sub.settings[:enable_as_k5_account] = {{ value: true }} if kind == "k5"
sub.save!
if kind == "copy"
  root.settings[:teachers_can_create_courses] = true; root.save!
end
t = mk.("P5 Teacher"); s = mk.("P5 Student"); s2 = mk.("P5 Pending")
c = Course.create!(account: sub, name: "P5 101", workflow_state: kind == "offer" ? "claimed" : (kind == "concluded" ? "completed" : "available"), license: kind == "license" ? "cc_by_sa" : nil)
if kind == "roster"
  b = c.course_sections.create!(name: "P5 B")
  ta = mk.("P5 Lim TA"); c.enroll_ta(ta, enrollment_state: "active", section: b, limit_privileges_to_course_section: true)
  c.enroll_student(mk.("P5 B Student"), enrollment_state: "active", section: b)
  c.enroll_designer(mk.("P5 Designer"), enrollment_state: "active")
  o = mk.("P5 Observer"); c.enroll_user(o, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s.id)
  c.enroll_student(mk.("P5 Invitee"))
end
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: kind == "offer" ? "invited" : "active")
if kind == "roles"
  r1 = root.roles.create!(name: "P5 Root Helper #{{rand(10**6)}}", base_role_type: "TaEnrollment")
  r2 = sub.roles.create!(name: "P5 Sub Learner #{{rand(10**6)}}", base_role_type: "StudentEnrollment")
  r3 = sub.roles.create!(name: "P5 Gone #{{rand(10**6)}}", base_role_type: "StudentEnrollment"); r3.update!(workflow_state: "inactive")
  r4 = root.roles.create!(name: "P5 Inactive Used #{{rand(10**6)}}", base_role_type: "StudentEnrollment"); r4.update!(workflow_state: "inactive")
  c.enroll_user(mk.("P5 Helper"), "TaEnrollment", role: r1, enrollment_state: "active")
  c.enroll_user(mk.("P5 Learner"), "StudentEnrollment", role: r2, enrollment_state: "active")
  c.enroll_user(mk.("P5 Old"), "StudentEnrollment", role: r4, enrollment_state: "active")
end
if %w[k5 tool].include?(kind)
  c.context_external_tools.create!(name: "P5 Tool", consumer_key: "k", shared_secret: "s", url: "http://example.com/launch",
    course_navigation: {{ enabled: true, text: "P5 Tool" }})
  c.groups.create!(name: "P5 Group") if kind == "k5"
end
if kind == "offer"
  e = c.enroll_student(s2); e.update_column(:workflow_state, "creation_pending")
  EnrollmentState.where(enrollment_id: e.id).update_all(state: "creation_pending")
end
User.where(id: [t.id, s.id, s2.id]).update_all(updated_at: 1.hour.ago)
Enrollment.where(course_id: c.id).update_all(updated_at: 1.hour.ago)
extra = {{}}
if kind == "roster"
  extra = {{ ta: User.find_by(name: "P5 Lim TA", id: c.enrollments.pluck(:user_id)).pseudonyms.first.id, observer: User.where(name: "P5 Observer", id: c.enrollments.pluck(:user_id)).first.pseudonyms.first.id }}
end
puts JSON.generate({{course: c.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id, users: [t.id, s.id, s2.id], root: root.id, sub: sub.id}}.merge(extra))
''')

def req(base, ids, who, method, path, body=None, accept="application/json"):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids[who])}
    data = body.encode() if body else None
    if data:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path.format(**ids), data=data, headers=h, method=method))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers)

def ids_norm(text, ids):
    for k in ("course", "root", "sub"):
        text = re.sub(rf"(?<!\d){ids[k]}(?!\d)", f"<{k}>", text)
    text = re.sub(r'(context_external_tool_|external_tools/|"role_)\d+', r"\1<t>", text)
    text = re.sub(r"(P5 (?:Root Helper|Sub Learner|Gone|Inactive Used)) \d+", r"\1", text)
    text = re.sub(r'"id":\s*(\d+)', '"id":<n>', text)
    text = re.sub(r'("args":\[)[^\]]*\]', r"\1<a>]", text)
    text = re.sub(r"id=\d+(\\u0026|&)", r"id=<t>\1", text)
    return text

def env(body, key):
    m = re.search(r'"' + key + r'":(\[.*?\])(,"[A-Z_]+":)', body, re.S)
    return m.group(1) if m else None

def summary(body):
    m = re.search(r'<table class="summary">.*?</table>', body, re.S)
    return m.group(0) if m else None

def state(ids):
    return runner(f'''
c = Course.find({ids["course"]})
puts JSON.generate(c.enrollments.order(:id).map {{ |e| [e.type, e.workflow_state, e.enrollment_state&.state, e.updated_at > 10.minutes.ago] }} +
  [User.where(id: {ids["users"]}).order(:id).map {{ |u| u.updated_at > 10.minutes.ago }}, c.workflow_state])
''')

ok = total = 0
def check(name, pairs, expect_rust=True):
    global ok, total
    bad = [n for n, a, b in pairs if a != b]
    total += len(pairs) + 1; ok += len(pairs) - len(bad) + (1 if served == expect_rust else 0)
    if served != expect_rust: bad.append("served")
    print(("same " if not bad else "DIFF ") + f"{name} ({'rust' if served else 'fallback'}) {bad}")
    for n, a, b in pairs:
        if a != b and n != "status":
            print(f"  {n} rails: {str(a)[:700]}\n  {n} rust:  {str(b)[:700]}")

# custom roles: settings page ENV ALL_ROLES and the summary table (read-only)
ids = setup("roles")
(sa, ba, _), (sb, bb, served) = req(RAILS, ids, "teacher", "GET", "/courses/{course}/settings", accept="text/html"), req(RUST, ids, "teacher", "GET", "/courses/{course}/settings", accept="text/html")
check("settings custom roles", [("status", sa, sb), ("ALL_ROLES", ids_norm(env(ba, "ALL_ROLES") or "", ids), ids_norm(env(bb, "ALL_ROLES") or "", ids)), ("summary", re.sub(r"\s+", " ", summary(ba) or ""), re.sub(r"\s+", " ", summary(bb) or ""))])

for kind in ("k5", "tool"):
    ids = setup(kind)
    for who in ("teacher", "student"):
        q = "/api/v1/courses/{course}/tabs?include[]=course_subject_tabs" if kind == "k5" else "/api/v1/courses/{course}/tabs"
        (sa, ba, _), (sb, bb, served) = req(RAILS, ids, who, "GET", q), req(RUST, ids, who, "GET", q)
        check(f"tabs {kind} {who}", [("status", sa, sb), ("body", ids_norm(ba, ids), ids_norm(bb, ids))])
    (sa, ba, _), (sb, bb, served) = req(RAILS, ids, "teacher", "GET", "/courses/{course}/settings", accept="text/html"), req(RUST, ids, "teacher", "GET", "/courses/{course}/settings", accept="text/html")
    check(f"settings tool tab {kind}", [("status", sa, sb), ("tabs", ids_norm(env(ba, "COURSE_SETTINGS_NAVIGATION_TABS") or str(re.findall(r'"sortable_tabs":(\[.*?\])', ba)), ids), ids_norm(env(bb, "COURSE_SETTINGS_NAVIGATION_TABS") or str(re.findall(r'"sortable_tabs":(\[.*?\])', bb)), ids))])

# roster under visibility levels, a concluded course, the license banner
def roster_env(body):
    keys = ("ALL_ROLES", "CONCLUDED_SECTIONS")
    out = {k: env(body, k) for k in keys}
    m = re.search(r'"pendingInvitationsCount":(\d+)', body); out["pending"] = m and m.group(1)
    return out
ids = setup("roster")
for who in ("teacher", "ta", "student", "observer"):
    (sa, ba, _), (sb, bb, served) = req(RAILS, ids, who, "GET", "/courses/{course}/users", accept="text/html"), req(RUST, ids, who, "GET", "/courses/{course}/users", accept="text/html")
    check(f"roster {who}", [("status", sa, sb), ("env", ids_norm(str(roster_env(ba)), ids), ids_norm(str(roster_env(bb)), ids))])
ids = setup("concluded")
(sa, ba, _), (sb, bb, served) = req(RAILS, ids, "teacher", "GET", "/courses/{course}/users", accept="text/html"), req(RUST, ids, "teacher", "GET", "/courses/{course}/users", accept="text/html")
check("roster concluded", [("status", sa, sb), ("env", ids_norm(str(roster_env(ba)), ids), ids_norm(str(roster_env(bb)), ids))])
ids = setup("license")
for who in ("teacher", "student"):
    (sa, ba, _), (sb, bb, served) = req(RAILS, ids, who, "GET", "/courses/{course}", accept="text/html"), req(RUST, ids, who, "GET", "/courses/{course}", accept="text/html")
    lic = lambda b: (re.search(r'  <div class="public-license".*?</div>\n  </div>\n<div id="wizard_box">', b, re.S) or re.search("$^", "")) and re.search(r'  <div class="public-license".*?</div>\n  </div>\n<div id="wizard_box">', b, re.S).group(0)
    check(f"license banner {who}", [("status", sa, sb), ("banner", lic(ba), lic(bb))])
# copy_course with date shifting (paired: it writes a course and a migration)
def mig(ids):
    return runner(f'''
cm = ContentMigration.where(source_course_id: {ids["course"]}).order(:id).last rescue nil
cm ||= ContentMigration.where(context_type: "Course").order(:id).last
puts JSON.generate([cm.workflow_state, cm.migration_settings.to_hash.except("source_course_id").to_a.map {{ |k, v| [k, v.is_a?(Hash) ? v.to_a : v] }}])
''')
for form in ("course[name]=P5+Copy&date_shift_options[shift_dates]=1&date_shift_options[old_start_date]=2026-01-01&date_shift_options[new_start_date]=2026-02-01",
             "course[name]=P5+Copy&adjust_dates[enabled]=1&adjust_dates[operation]=remove_dates&date_shift_options[old_start_date]=2026-01-01"):
    a, b = setup("copy"), setup("copy")
    (sa, ba, _), (sb, bb, served) = req(RAILS, a, "teacher", "POST", "/courses/{course}/copy", form, accept="text/html"), req(RUST, b, "teacher", "POST", "/courses/{course}/copy", form, accept="text/html")
    check("copy_course " + form.split("&")[1][:30], [("status", sa, sb), ("migration", mig(a) if sa < 400 else None, mig(b) if sb < 400 else None)])
runner('root = Account.default; root.settings.delete(:teachers_can_create_courses); root.save!; puts "[]"')

# offer: invited + creation_pending enrollments
a, b = setup("offer"), setup("offer")
(sa, ba, _), (sb, bb, served) = req(RAILS, a, "teacher", "PUT", "/api/v1/courses/{course}", "course[event]=offer"), req(RUST, b, "teacher", "PUT", "/api/v1/courses/{course}", "course[event]=offer")
check("offer event", [("status", sa, sb), ("body", ids_norm(re.sub(r'"(uuid|created_at|calendar)":("[^"]*"|\{[^}]*\})', "", ba), a), ids_norm(re.sub(r'"(uuid|created_at|calendar)":("[^"]*"|\{[^}]*\})', "", bb), b)), ("rows", state(a), state(b))])
a, b = setup("offer"), setup("offer")
(sa, ba, _), (sb, bb, served) = req(RAILS, a, "teacher", "PUT", "/api/v1/courses/{course}", "course[event]=offer&course[name]=P5+Offered"), req(RUST, b, "teacher", "PUT", "/api/v1/courses/{course}", "course[event]=offer&course[name]=P5+Offered")
check("offer with fields", [("status", sa, sb), ("rows", state(a), state(b))])
print(f"{ok}/{total}")
