#!/usr/bin/env python3
"""Gate 1: POST /courses/:id/enroll_users (the Add People modal: user_tokens,
role_id, course_section_id, limit_privileges_to_course_section). Paired
Rails/Rust courses; compares status, the JSON (ids normalized) and the rows
written."""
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

def setup(kind):
    return runner(f'''
Account.site_admin
root = Account.default
kind = "{kind}"
mk = ->(n) {{ u = User.create!(name: n, sortable_name: n.split.reverse.join(", ")); u.pseudonyms.create!(unique_id: "#{{n.parameterize}}#{{rand(10**8)}}@example.com", account: root); u.communication_channels.create!(path: "#{{n.parameterize}}#{{rand(10**8)}}@example.com", path_type: "email").confirm!; u }}
t = mk.("Enroll Teacher"); n = mk.("New Person"); n2 = mk.("Second Person")
c = Course.create!(account: root, name: "Enroll 101", course_code: "EN", workflow_state: kind == "unpublished" ? "claimed" : "available")
c.enroll_teacher(t, enrollment_state: "active")
sec = c.course_sections.create!(name: "Section B")
role = root.roles.where(name: "Custom Learner").first || root.roles.create!(name: "Custom Learner", base_role_type: "StudentEnrollment")
ta_role = Role.get_built_in_role("TaEnrollment", root_account_id: root.id)
if %w[assignment da].include?(kind)
  c.assignments.create!(title: "hw", points_possible: 10, due_at: 2.days.from_now, workflow_state: "published")
  c.assignments.create!(title: "unpublished hw", points_possible: 5, workflow_state: "unpublished")
  if kind == "da"
    a = c.assignments.create!(title: "only B", points_possible: 3, due_at: 3.days.from_now, only_visible_to_overrides: true, workflow_state: "published")
    a.assignment_overrides.create!(set: sec, due_at: 4.days.from_now, due_at_overridden: true)
  end
end
c.enroll_student(n, enrollment_state: "active") if %w[existing existing_asg].include?(kind)
if %w[was_completed was_rejected was_deleted was_dated].include?(kind)
  ex = c.enroll_student(n, enrollment_state: "active")
  case kind
  when "was_completed" then ex.complete!
  when "was_rejected" then ex.update!(workflow_state: "invited"); ex.reject!
  when "was_deleted" then ex.destroy
  when "was_dated" then ex.update!(start_at: 1.day.ago, end_at: 30.days.from_now)
  end
end
c.assignments.create!(title: "hw", points_possible: 10, workflow_state: "published") if kind == "existing_asg"
[n, n2].each {{ |u| u.update_column(:updated_at, 1.hour.ago) }}
puts JSON.generate(course: c.id, teacher_p: t.pseudonyms.first.id, user: n.id, user2: n2.id, token: n.token, token2: n2.token,
  role: role.id, ta_role: ta_role.id, section: sec.id, cc: n.communication_channel.id, pseud: n.pseudonyms.first.id)
''')

def rows(ids):
    return runner(f'''
es = Enrollment.where(course_id: {ids["course"]}, user_id: [{ids["user"]}, {ids["user2"]}]).order(:id)
puts JSON.generate(es.map {{ |e| [e.type, e.role.name, e.workflow_state, e.course_section.name, e.limit_privileges_to_course_section, e.enrollment_state.state, e.uuid.length, e.start_at.nil?, e.sis_batch_id, e.updated_at > 1.minute.ago] }} +
  [User.where(id: [{ids["user"]}, {ids["user2"]}]).order(:id).map {{ |u| u.updated_at > 10.minutes.ago }},
   UserAccountAssociation.where(user_id: {ids["user"]}).count,
   Submission.where(user_id: [{ids["user"]}, {ids["user2"]}], assignment: Assignment.where(context_id: {ids["course"]})).order(:user_id).joins(:assignment).order("assignments.title")
     .map {{ |x| [x.user_id == {ids["user"]} ? 1 : 2, x.assignment.title, x.workflow_state, x.cached_due_date && ((x.cached_due_date - x.assignment.due_at) / 86400.0).round] }},
   Score.joins(:enrollment).where(enrollments: {{course_id: {ids["course"]}, user_id: [{ids["user"]}, {ids["user2"]}]}}).order("enrollments.user_id", :assignment_group_id)
     .map {{ |x| [x.enrollment.user_id == {ids["user"]} ? 1 : 2, x.course_score, x.assignment_group_id.nil?, x.current_score, x.final_score, x.workflow_state] }}])
''')

def post(base, ids, form, as_json):
    data = []
    for k, v in form:
        for key in ("token", "token2", "role", "ta_role", "section"):
            v = v.replace(f"<{key}>", str(ids[key]))
        data.append((k, v))
    h = {"Host": "www.example.com", "Accept": "application/json, text/plain, */*", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(ids["teacher_p"])}
    if as_json:
        # axios, as ui/shared/add-people/react/api_client.js posts it
        obj = {"user_tokens": [v for k, v in data if k == "user_tokens[]"]}
        for k, v in data:
            if k != "user_tokens[]":
                obj[k] = {"true": True, "false": False}.get(v, int(v) if v.isdigit() else v)
        body, h["Content-Type"] = json.dumps(obj).encode(), "application/json;charset=UTF-8"
    else:
        body, h["Content-Type"] = urllib.parse.urlencode(data).encode(), "application/x-www-form-urlencoded"
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/courses/{ids['course']}/enroll_users", data=body, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode()
    for k in ("course", "user", "user2", "role", "ta_role", "section", "cc", "pseud"):
        body = re.sub(rf"(?<!\d){ids[k]}(?!\d)", f"<{k}>", body)
    body = re.sub(r'"id":\d+', '"id":<eid>', body)
    body = re.sub(r'"(communication_channel_id|pseudonym_id)":\d+', r'"\1":<other>', body)
    body = re.sub(r'(person)\d+@', r'\1<n>@', body)
    return r.status, r.headers.get("Content-Type"), body, rust_served(r.headers)

CASES = [
    ("custom role", "plain", [("user_tokens[]", "<token>"), ("role_id", "<role>"), ("course_section_id", "<section>"), ("limit_privileges_to_course_section", "false")], True),
    ("ta limited", "plain", [("user_tokens[]", "<token>"), ("role_id", "<ta_role>"), ("course_section_id", "<section>"), ("limit_privileges_to_course_section", "true")], True),
    ("no section", "plain", [("user_tokens[]", "<token>"), ("role_id", "<role>")], True),
    ("unpublished", "unpublished", [("user_tokens[]", "<token>"), ("role_id", "<role>")], True),
    ("bad token", "plain", [("user_tokens[]", "999999_abc"), ("role_id", "<role>")], True),
    ("two users", "plain", [("user_tokens[]", "<token2>"), ("user_tokens[]", "<token>"), ("role_id", "<role>")], True),
    ("existing other role", "existing", [("user_tokens[]", "<token>"), ("role_id", "<role>")], True),
    ("existing same role", "existing", [("user_tokens[]", "<token>")], True),
    ("existing limit change", "existing", [("user_tokens[]", "<token>"), ("limit_privileges_to_course_section", "true")], True),
    ("re-add completed", "was_completed", [("user_tokens[]", "<token>")], True),
    ("re-add rejected", "was_rejected", [("user_tokens[]", "<token>")], True),
    ("re-add deleted", "was_deleted", [("user_tokens[]", "<token>")], True),
    ("re-add dated", "was_dated", [("user_tokens[]", "<token>")], True),
    ("assignment", "assignment", [("user_tokens[]", "<token>"), ("role_id", "<role>")], True),
    ("assignment two", "assignment", [("user_tokens[]", "<token2>"), ("user_tokens[]", "<token>")], True),
    ("da section B", "da", [("user_tokens[]", "<token>"), ("course_section_id", "<section>")], True),
    ("da default section", "da", [("user_tokens[]", "<token>")], True),
    ("existing with assignment", "existing_asg", [("user_tokens[]", "<token>")], True),
]
ok = total = 0
for (name, kind, form, expect_rust), as_json in [(c, j) for c in CASES for j in (True, False)]:
    name += " json" if as_json else " form"
    a, b = setup(kind), setup(kind)
    (sa, ta, ba, _), (sb, tb, bb, rust) = post(RAILS, a, form, as_json), post(RUST, b, form, as_json)
    ra, rb = rows(a), rows(b)
    # `User.from_tokens` is `User.where(id:)` with no ORDER BY, so the list is compared as a set
    def as_set(body):
        try:
            return sorted(json.dumps(x, sort_keys=False) for x in json.loads(body))
        except ValueError:
            return body
    checks = [("status", sa == sb), ("type", ta == tb), ("body", as_set(ba) == as_set(bb)), ("rows", ra == rb), ("served", rust == expect_rust)]
    for _, g in checks:
        total += 1; ok += g
    bad = [n for n, g in checks if not g]
    print(("same " if not bad else "DIFF ") + f"{name} ({'rust' if rust else 'fallback'}) {sa} {ra} {bad}")
    if bad:
        print("  rails", sa, ta, ba[:600], "\n  rust ", sb, tb, bb[:600], "\n  rows", ra, "\n      ", rb)
print(f"{ok}/{total}")
