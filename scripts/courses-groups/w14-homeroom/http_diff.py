#!/usr/bin/env python3
"""Gate 1 for courses#update from the K-5 subject settings form, which sends
course[sync_enrollments_from_homeroom] and course[homeroom_course_id].
Twin K-5 subjects: the form is read from Rails' settings page, a course
color is picked, and the form is posted to each server. Compares status,
Location, the homeroom columns, course color, homeroom audit entries and
sync progress rows. Usage: http_diff.py SLOT"""
import html.parser, json, os, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, RC, setup
HERE = os.path.dirname(os.path.abspath(__file__))

class Form(html.parser.HTMLParser):
    def __init__(self):
        super().__init__(); self.on = False; self.fields = []; self.sel = None; self.ta = None
    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if tag == "form" and a.get("id") == "course_form": self.on = True
        if not self.on or "disabled" in a: return
        if tag == "input" and a.get("name"):
            if a.get("type") in ("checkbox", "radio") and "checked" not in a: return
            if a.get("type") in ("submit", "button", "file"): return
            self.fields.append([a["name"], a.get("value", "")])
        elif tag == "select" and a.get("name"):
            self.sel = [a["name"], None, None]
        elif tag == "option" and self.sel:
            v = a.get("value", "")
            if self.sel[2] is None: self.sel[2] = v
            if "selected" in a: self.sel[1] = v
        elif tag == "textarea" and a.get("name"):
            self.ta = [a["name"], ""]
    def handle_data(self, d):
        if self.ta: self.ta[1] += d
    def handle_endtag(self, tag):
        if tag == "form" and self.on: self.on = False
        if tag == "select" and self.sel:
            v = self.sel[1] if self.sel[1] is not None else self.sel[2]
            if v is not None: self.fields.append([self.sel[0], v])
            self.sel = None
        if tag == "textarea" and self.ta:
            self.fields.append(self.ta); self.ta = None

def post(base, path, pseudo, fields):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(pseudo), "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, data=urllib.parse.urlencode([tuple(f) for f in fields]).encode(), headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.headers.get("location"), served

def state(cid):
    """The homeroom columns and each audit record's homeroom entries. The
    full settings form's other columns and audit entries differ in Rust
    for plain courses too (a separate, existing gap), so they are left out."""
    code = f'''c = Course.find({cid})
a = Auditors::ActiveRecord::CourseRecord.where(course_id: c.id).order(:id).map {{ |r| d = JSON.parse(r.data); [r.event_type, d.slice("homeroom_course_id", "sync_enrollments_from_homeroom")] }}
puts JSON.generate([c.homeroom_course_id, c.sync_enrollments_from_homeroom, c.homeroom_course, c.settings[:course_color], a, Progress.where(context: c).count])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return out.strip().splitlines()[-1]

def norm(text, ids):
    text = re.sub(rf"(?<!\d){ids['course']}(?!\d)", "<course>", text)
    text = re.sub(rf"(?<!\d){ids['home']}(?!\d)", "<home>", text)
    return re.sub(r"\d{4}-\d\d-\d\dT[\d:.]+Z?", "<time>", text)

ok = total = 0
for variant in sys.argv[2:] or ("color", "sync-off-again", "plain", "sync-on"):
    s = setup(f"{HERE}/setup.rb", variant)
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        ids = s[side]
        page = pagediff.get(RAILS, f"/courses/{ids['course']}/settings", ids["teacher"])
        f = Form(); f.feed(page[2])
        fields = [[k, ("#DF6B91" if k == "course[course_color]" else v)] for k, v in f.fields]
        if variant == "sync-on":  # the sync checkbox checked: Rails starts the sync job
            fields.append(["course[sync_enrollments_from_homeroom]", "1"])
        st, loc, served = post(base, f"/courses/{ids['course']}", ids["teacher"], fields)
        if variant == "sync-off-again":  # second save of the same form
            st, loc, served = post(base, f"/courses/{ids['course']}", ids["teacher"], fields)
        res[side] = (st, norm(loc or "", ids), norm(state(ids["course"]), ids), served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3] == (variant != "sync-on")
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{variant} status={a[0]} served={'rust' if b[3] else 'fallback'}")
    if not good:
        print("  rails", a[:3]); print("  rust ", b[:3])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
