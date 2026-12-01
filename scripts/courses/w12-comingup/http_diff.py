#!/usr/bin/env python3
"""Gate 1: the course home's Coming Up and teacher to-do list (the dashboard
renderer with `contexts: [@context]`): events, due dates with section
overrides (DA), submissions needing grading, a section-limited TA and a
concluded teacher. Read-only, so one course serves both sides."""
import difflib, html.parser, json, re, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 9
RC = f"canvas-test-server-{SLOT}"
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
RAILS, RUST = f"http://{ip(RC)}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

s = runner(r'''
Account.site_admin
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("CU Teacher"); ta = mk.("CU TA"); done = mk.("CU Done"); s1 = mk.("CU Student A"); s2 = mk.("CU Student B")
courses = {}
%w[events todo da many empty].each do |kind|
  c = Course.create!(account: root, name: "Coming #{kind}", course_code: "CU-#{kind}", workflow_state: "available")
  secB = c.course_sections.create!(name: "B")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_ta(ta, enrollment_state: "active", section: secB, limit_privileges_to_course_section: true)
  c.enroll_teacher(done, enrollment_state: "active").conclude
  c.enroll_student(s1, enrollment_state: "active")
  c.enroll_student(s2, enrollment_state: "active", section: secB)
  case kind
  when "events"
    c.calendar_events.create!(title: "Exam <b>", start_at: 2.days.from_now.change(min: 0))
    c.assignments.create!(title: "Essay & draft", points_possible: 10, due_at: 3.days.from_now.change(min: 0), workflow_state: "published")
  when "todo"
    a = c.assignments.create!(title: "Graded work", points_possible: 5, due_at: 1.day.ago, submission_types: "online_text_entry", workflow_state: "published")
    a.submit_homework(s1, submission_type: "online_text_entry", body: "x")
    a.submit_homework(s2, submission_type: "online_text_entry", body: "y")
  when "da"
    a = c.assignments.create!(title: "Only B", points_possible: 3, due_at: 2.days.from_now.change(min: 0), only_visible_to_overrides: true, workflow_state: "published")
    a.assignment_overrides.create!(set: secB, due_at: 4.days.from_now.change(min: 0), due_at_overridden: true)
    b = c.assignments.create!(title: "Everyone, B later", points_possible: 1, due_at: 2.days.from_now.change(min: 0), workflow_state: "published")
    b.assignment_overrides.create!(set: secB, due_at: 5.days.from_now.change(min: 0), due_at_overridden: true)
  when "many"
    6.times { |i| c.calendar_events.create!(title: "Ev #{i}", start_at: (i + 1).days.from_now.change(min: 0)) }
    a = c.assignments.create!(title: "Due soon", points_possible: 2, due_at: 1.day.from_now.change(min: 0), submission_types: "online_text_entry", workflow_state: "published")
    a.submit_homework(s1, submission_type: "online_text_entry", body: "x")
  end
  courses[kind] = c.id
end
puts JSON.generate(courses: courses, users: {teacher: t.pseudonyms.first.id, ta: ta.pseudonyms.first.id, done: done.pseudonyms.first.id, student: s1.pseudonyms.first.id})
''')

class Dom(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}
    def __init__(self, targets=("content", "right-side", "breadcrumbs", "section-tabs", "flash_message_holder", "flashalert_message_holder")):
        super().__init__(convert_charrefs=True)
        self.targets, self.lines, self.depth, self.cap = set(targets), [], 0, None
    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if self.cap is None and a.get("id") in self.targets:
            self.cap = self.depth
        if self.cap is not None:
            parts = []
            for k, v in sorted(attrs):
                v = " ".join((v or "").split())
                if k == "value" and a.get("name") == "authenticity_token":
                    v = "<csrf>"
                parts.append(f'{k}="{v}"')
            self.lines.append("  " * (self.depth - self.cap) + f"<{tag} {' '.join(parts)}>")
        if tag not in self.VOID:
            self.depth += 1
    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1
    def handle_endtag(self, tag):
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
            if self.cap is not None and self.depth == self.cap:
                self.cap = None
    def handle_data(self, data):
        t = " ".join(data.split())
        if self.cap is not None and t:
            self.lines.append("  " * (self.depth - self.cap) + t)

def dom(t):
    d = Dom(); d.feed(t); return d.lines



def get(base, who, cid):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s["users"][who])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(f"{base}/courses/{cid}", headers=h))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode()
    body = re.sub(r'(authenticity_token"?\s*(?:value=|:)\s*)"[^"]*"', r'\1"<csrf>"', body)
    return r.status, body, rust_served(r.headers)

def right(body):
    d = Dom(targets=("right-side",)); d.feed(body); return d.lines

ok = total = 0
for kind, cid in s["courses"].items():
    for who in ("teacher", "ta", "done", "student"):
        (sa, ba, _), (sb, bb, rust) = get(RAILS, who, cid), get(RUST, who, cid)
        la, lb = right(ba), right(bb)
        # a section-limited grader's to-do counts go to Rails (the shared count limits to its sections)
        expect_rust = True
        good = sa == sb and la == lb and rust == expect_rust
        total += 1; ok += good
        print(("same " if good else "DIFF ") + f"{kind} {who} ({'rust' if rust else 'fallback'}) {sa} items={sum(1 for l in la if l.strip().startswith('<li'))}")
        if la != lb:
            print("\n".join(list(difflib.unified_diff(la, lb, lineterm="", n=1))[:30]))
print(f"{ok}/{total}")
