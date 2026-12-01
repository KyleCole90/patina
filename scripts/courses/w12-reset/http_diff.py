"""Gate 1 for courses#reset_content (API and HTML) on slot argv[1].
Paired setups: Rails resets course a, Rust resets course b; the response and
every row reset_content writes are compared with ids normalized."""
import json, re, subprocess, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402

SLOT = sys.argv[1] if len(sys.argv) > 1 else "9"
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(RC)}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    r = subprocess.run(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], capture_output=True, text=True)
    if r.returncode:
        sys.exit("runner failed:\n" + "\n".join(l for l in r.stderr.splitlines() if "DEPRECATION" not in l)[:1500])
    return json.loads(r.stdout.strip().splitlines()[-1])

def setup(kind):
    return runner(f'''
Account.site_admin
root = Account.default
kind = "{kind}"
root.disable_feature!(:reset_uuid_on_course_reset) if kind == "nouuid"
root.enable_feature!(:reset_uuid_on_course_reset) if kind != "nouuid"
mk = ->(n) {{ u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{{n.parameterize}}#{{rand(10**8)}}@example.com", account: root); u }}
sub = root.sub_accounts.create!(name: "RC Sub")
t = mk.("RC Teacher"); s = mk.("RC Student"); adm = mk.("RC Admin")
root.account_users.create!(user: adm)
c = Course.create!(account: sub, name: "RC 101", workflow_state: "available", sis_source_id: "rc#{{rand(10**9)}}",
  integration_id: "ri#{{rand(10**9)}}", default_view: "feed", syllabus_body: "<p>hi</p>", license: "cc_by", default_wiki_editing_roles: "teachers,students",
  public_description: "desc", is_public: true, start_at: Time.utc(2026, 1, 5), conclude_at: Time.utc(2026, 6, 1))
c.enroll_teacher(t, enrollment_state: "active") unless kind == "noadmin"
c.enroll_student(s, enrollment_state: "active")
c.enroll_student(mk.("RC Gone"), enrollment_state: "active").destroy
b = c.course_sections.create!(name: "RC B")
c.enroll_student(mk.("RC B Student"), enrollment_state: "active", section: b)
c.assignments.create!(title: "A1")
Favorite.create!(user: s, context: c)
Favorite.create!(user: adm, context: c)
MasterCourses::MasterTemplate.set_as_master_course(c) if kind == "blueprint"
User.where(id: c.all_enrollments.select(:user_id)).or(User.where(id: adm.id)).update_all(updated_at: 1.hour.ago)
Enrollment.where(course_id: c.id).update_all(updated_at: 1.hour.ago)
Course.where(id: c.id).update_all(updated_at: 1.hour.ago)
puts JSON.generate({{t0: Time.now.utc.iso8601(6), course: c.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id, admin: adm.pseudonyms.first.id, root: root.id, sub: sub.id, section: b.id}})
''')

def state(ids):
    return runner(f'''
oc = Course.find({ids["course"]})
nc = oc.replacement_course_id && Course.find(oc.replacement_course_id)
skip = %w[id created_at updated_at uuid]
cols = ->(c) {{ c && c.attributes_before_type_cast.except(*skip).transform_values {{ |v| v.is_a?(Time) ? v.utc.iso8601 : v }} }}
recent = ->(t) {{ t && t > 5.minutes.ago }}
cids = [oc.id, nc&.id].compact
norm = ->(h) {{ h.to_a.map {{ |k, v| [k, v == oc.id ? "<old>" : (nc && v == nc.id ? "<new>" : v)] }} }}
out = {{
  old: norm.(cols.(oc)), new: nc && norm.(cols.(nc)),
  uuid_kept: nc && [oc.uuid.present?, nc.uuid.present? && nc.uuid != oc.uuid, nc.uuid&.length],
  touched: [recent.(oc.updated_at), nc && recent.(nc.updated_at)],
  sections: CourseSection.where(id: CourseSection.where(course_id: cids).select(:id)).order(:id).map {{ |x| [x.course_id == oc.id ? "<old>" : "<new>", recent.(x.updated_at)] }},
  enrollments: Enrollment.where(course_id: cids).order(:id).map {{ |e| [e.type, e.workflow_state, e.course_id == oc.id ? "<old>" : "<new>", recent.(e.updated_at)] }},
  favorites: Favorite.where(context_type: "Course", context_id: cids).order(:id).map {{ |f| [f.context_id == oc.id ? "<old>" : "<new>", recent.(f.updated_at)] }},
  assoc: CourseAccountAssociation.where(course_id: cids).order(:id).map {{ |a| [a.course_id == oc.id ? "<old>" : "<new>", a.course_section_id.nil?, a.depth, a.account_id == {ids["root"]} ? "root" : "sub"] }},
  policies: PostPolicy.where(course_id: cids).order(:id).map {{ |p| [p.course_id == oc.id ? "<old>" : "<new>", p.assignment_id.nil?, p.post_manually] }},
  audit: Auditors::ActiveRecord::CourseRecord.where(course_id: cids).order(:id).map {{ |r| [r.event_type, r.event_source, r.course_id == oc.id ? "<old>" : "<new>", r.account_id == {ids["sub"]}, r.data.gsub(oc.id.to_s, "<old>").gsub((nc&.id || 0).to_s, "<new>"), r.request_id.present?] }},
  users: User.where(id: Enrollment.where(course_id: cids).select(:user_id)).or(User.where(id: Pseudonym.where(id: {ids["admin"]}).select(:user_id))).order(:id).map {{ |u| [u.name, recent.(u.updated_at)] }},
  # jobs since the reset; each side's state is read before the other side resets
  jobs: nc ? Delayed::Job.where("created_at >= ?", oc.updated_at - 0.2).pluck(:tag).sort : [],
}}
puts JSON.generate(out)
''')

def req(base, ids, who, method, path, body=None, accept="application/json"):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids[who])}
    data = body.encode() if body is not None else None
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try:
        r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(base + path.format(**ids), data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), rust_served(r.headers), r.headers.get("Location")

def norm_body(text, ids, st):
    try:
        v = json.loads(text)
    except Exception:
        return re.sub(r"\s+", " ", text)[:300]
    if isinstance(v, dict):
        for k in ("id", "uuid", "created_at", "lti_context_id", "calendar"):
            v.pop(k, None)
    t = json.dumps(v, sort_keys=True)
    return re.sub(rf"(?<!\d){ids['course']}(?!\d)", "<old>", t)

def scrub(v, ids):
    t = json.dumps(v, sort_keys=True)
    t = re.sub(rf"(?<!\d){ids['sub']}(?!\d)", "\"sub\"", t)
    t = re.sub(r"\b(rc|ri)\d+", r"\1<n>", t)
    t = re.sub(r"syllabus_updated_at: [0-9: -]+UTC", "syllabus_updated_at: <t>", t)
    return t

same = total = 0
def check(name, pairs, served):
    global same, total
    total += 1
    bad = [k for k, a, b in pairs if a != b]
    if not served:
        bad.append("served")
    if bad:
        print(f"DIFF {name} {'(fallback)' if not served else ''} {bad}")
        for k, a, b in pairs:
            if a != b:
                try:
                    da, db = dict(json.loads(a)), dict(json.loads(b))
                    for f in sorted(set(da) | set(db)):
                        if da.get(f) != db.get(f):
                            print(f"  {k}.{f}: rails={json.dumps(da.get(f))[:200]} rust={json.dumps(db.get(f))[:200]}")
                    i = next((n for n, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
                    print(f"  {k} first diff at {i}: rails=...{a[max(0,i-80):i+80]!r}\n    rust=...{b[max(0,i-80):i+80]!r}")
                    continue
                except Exception as ex:
                    print("  (no field diff:", repr(ex)[:120], ")")
                print(f"  {k}:\n    rails={json.dumps(a)[:900]}\n    rust ={json.dumps(b)[:900]}")
    else:
        same += 1
        print(f"same {name}")

CASES = [
    ("api admin", "plain", "admin", "/api/v1/courses/{course}/reset_content", "application/json"),
    ("api teacher", "plain", "teacher", "/api/v1/courses/{course}/reset_content", "application/json"),
    ("api student 401", "plain", "student", "/api/v1/courses/{course}/reset_content", "application/json"),
    ("api blueprint 400", "blueprint", "admin", "/api/v1/courses/{course}/reset_content", "application/json"),
    ("api no reset_uuid", "nouuid", "admin", "/api/v1/courses/{course}/reset_content", "application/json"),
    ("api no admins", "noadmin", "admin", "/api/v1/courses/{course}/reset_content", "application/json"),
    ("html admin", "plain", "admin", "/courses/{course}/reset", "text/html"),
]
for name, kind, who, path, accept in CASES:
    a, b = setup(kind), setup(kind)
    sa, ba, _, la = req(RAILS, a, who, "POST", path, "", accept)
    xa = state(a)
    sb, bb, served, lb = req(RUST, b, who, "POST", path, "", accept)
    xb = state(b)
    loc = lambda l, ids, x: l and re.sub(r"/courses/\d+/", "/courses/<new>/", l.replace(RAILS, "").replace(RUST, "").replace("http://www.example.com", ""))
    check(name, [("status", sa, sb), ("body", scrub(norm_body(ba, a, sa), a), scrub(norm_body(bb, b, sb), b)), ("location", loc(la, a, xa), loc(lb, b, xb))]
          + [(k, scrub(xa[k], a), scrub(xb[k], b)) for k in xa], served)
print(f"{same}/{total}")
sys.exit(0 if same == total else 1)
