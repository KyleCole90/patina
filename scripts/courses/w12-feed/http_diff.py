#!/usr/bin/env python3
"""Gate 1: courses#show feed view with stream items (the shared
`shared/_recent_activity` renderer), plus GET /dashboard/stream_items to show
the extraction left the dashboard unchanged."""
import difflib, json, re, subprocess, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 9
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
t = mk.("Stream Teacher"); sa = mk.("Stream Student A"); sb = mk.("Stream Student B"); ta = mk.("Stream Section TA")
c = Course.create!(account: root, name: "Stream 101", course_code: "S101", workflow_state: "available", default_view: "feed")
secA = c.course_sections.create!(name: "A"); secB = c.course_sections.create!(name: "B")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(sa, enrollment_state: "active", section: secA)
c.enroll_student(sb, enrollment_state: "active", section: secB)
c.enroll_ta(ta, enrollment_state: "active", section: secA, limit_privileges_to_course_section: true)
c.announcements.create!(title: "everyone news", message: "hi", user: t)
a = c.announcements.build(title: "only A news", message: "a", user: t); a.is_section_specific = true; a.course_sections = [secA]; a.save!
b = c.announcements.build(title: "only B news", message: "b", user: t); b.is_section_specific = true; b.course_sections = [secB]; b.save!
d = c.discussion_topics.build(title: "only B talk", message: "b", user: t); d.is_section_specific = true; d.course_sections = [secB]; d.save!
c.discussion_topics.create!(title: "open talk", message: "x", user: t)
t.initiate_conversation([sa]).add_message("hello there from the teacher " * 12)
cv = sb.initiate_conversation([t]); cv.add_message("question from b"); t.conversation_participant(cv.conversation_id).add_message("answer to b")
puts JSON.generate(sa: sa.pseudonyms.first.id, sb: sb.pseudonyms.first.id, t: t.pseudonyms.first.id, ta: ta.pseudonyms.first.id, course: c.id)
''')

def get(base, who, path="/dashboard/stream_items"):
    req = urllib.request.Request(base + path, headers={"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(s[who])})
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, re.sub(r"\s+", " ", r.read().decode()), rust_served(r.headers)

ok = total = 0
for who in ("sa", "sb", "t", "ta"):
    total += 1
    (a, ba, _), (b, bb, rust) = get(RAILS, who), get(RUST, who)
    titles = re.findall(r"(\w+ (?:news|talk)|Conversation Messages?|hello there|answer to b|question from b)", ba)
    same = a == b and ba == bb and rust
    ok += same
    print(("same " if same else "DIFF ") + f"{who} ({'rust' if rust else 'fallback'}) {sorted(set(titles))}" + ("" if same else "\n" + "\n".join(list(difflib.unified_diff(re.sub(r">\s*<", ">\n<", ba).splitlines(), re.sub(r">\s*<", ">\n<", bb).splitlines(), lineterm="", n=0))[:30])))
def content(body):
    m = re.search(r'<div id="content".*?<div id="right-side-wrapper"', body)
    return m.group(0) if m else body[:2000]

for who in ("sa", "sb", "t"):
    total += 1
    (a, ba, _), (b, bb, rust) = get(RAILS, who, f"/courses/{s['course']}"), get(RUST, who, f"/courses/{s['course']}")
    ca, cb = content(ba), content(bb)
    same = a == b and ca == cb and rust
    ok += same
    print(("same " if same else "DIFF ") + f"course feed {who} ({'rust' if rust else 'fallback'}) status={a}" + ("" if same else "\n" + "\n".join(list(difflib.unified_diff(re.sub(r">\s*<", ">\n<", ca).splitlines(), re.sub(r">\s*<", ">\n<", cb).splitlines(), lineterm="", n=0))[:40])))
print(f"{ok}/{total} same")
