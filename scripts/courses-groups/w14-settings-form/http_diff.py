#!/usr/bin/env python3
"""Gate 1 for courses#update from the whole course settings form (as the
browser sends it, read from Rails' settings page), with edits: the course
row, settings and audit records must match Rails. Twin courses; the audit
data is compared as a dict (key order aside). Usage: http_diff.py SLOT [case...]"""
import html.parser, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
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
    code = f'''c = Course.find({cid})
own = ->(v) {{ v.is_a?(Integer) && v > 0 ? "own" : v }}
a = Auditors::ActiveRecord::CourseRecord.where(course_id: c.id).order(:id).map {{ |r| d = JSON.parse(r.data); d["grading_standard_id"] = d["grading_standard_id"].map(&own) if d["grading_standard_id"]; [r.event_type, r.event_source, d.sort.to_h] }}
puts JSON.generate([c.attributes.except("updated_at", "created_at", "id", "uuid", "lti_context_id", "account_id", "root_account_id", "enrollment_term_id", "wiki_id", "settings").merge("grading_standard_id" => c.grading_standard_id && (c.grading_standard_id == 0 ? 0 : "own")), c.settings.except(:syllabus_updated_at).sort.to_h, a])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

EDITS = {
    "as is": ("plain", {}),
    "wiki and name": ("plain", {"course[default_wiki_editing_roles]": "teachers,students", "course[name]": "Form 2"}),
    "scheme as is": ("scheme", {}),
    "scheme off": ("scheme", {"course[course_grading_standard_enabled]": None}),
    "scheme on plain": ("plain", {"course[course_grading_standard_enabled]": "1"}),
    # rewrites the wiki pages' roles through their saves: stays on Rails
    "wiki update_default_pages": ("plain", {"course[default_wiki_editing_roles]": "teachers,students", "update_default_pages": "1"}),
}
ok = total = 0
for name in sys.argv[2:] or list(EDITS):
    fix, edits = EDITS[name]
    s = setup(f"{HERE}/setup.rb", fix)
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        ids = s[side]
        page = pagediff.get(RAILS, f"/courses/{ids['course']}/settings", ids["teacher"])
        f = Form(); f.feed(page[2])
        fields = [list(x) for x in f.fields]
        for k, v in edits.items():
            if v is None:  # uncheck: keep only the hidden "0"
                seen = [i for i, x in enumerate(fields) if x[0] == k]
                for i in seen[1:][::-1]:
                    del fields[i]
            elif k in ("course[course_grading_standard_enabled]", "update_default_pages"):
                fields.append([k, v])
            else:
                fields = [[a, (v if a == k else b)] for a, b in fields]
        st, loc, served = post(base, f"/courses/{ids['course']}", ids["teacher"], fields)
        res[side] = (st, (loc or "").replace(str(ids["course"]), "<c>"), state(ids["course"]), served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3] == ("update_default_pages" not in edits)
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{name} status={a[0]} served={'rust' if b[3] else 'fallback'}")
    if not good:
        ra, rb = a[2], b[2]
        for k in sorted(set(ra[0]) | set(rb[0])):
            if ra[0].get(k) != rb[0].get(k):
                print(f"  col {k}: rails={ra[0].get(k)!r} rust={rb[0].get(k)!r}")
        for k in sorted(set(ra[1]) | set(rb[1])):
            if ra[1].get(k) != rb[1].get(k):
                print(f"  setting {k}: rails={ra[1].get(k)!r} rust={rb[1].get(k)!r}")
        for i, (x, y) in enumerate(zip(ra[2], rb[2])):
            for k in sorted(set(x[2]) | set(y[2])):
                if x[2].get(k) != y[2].get(k):
                    print(f"  audit{i} {k}: rails={x[2].get(k)!r} rust={y[2].get(k)!r}")
        if len(ra[2]) != len(rb[2]):
            print("  audit counts", len(ra[2]), len(rb[2]))
print(f"{ok}/{total} identical")
sys.exit(ok != total)
