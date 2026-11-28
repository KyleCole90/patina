#!/usr/bin/env python3
"""Gate 1 for the modules tail (round 3). JSON parity for reads; writes go to twin
modules (Rails -> A, Rust -> B) and compare bodies with ids normalized plus stored rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON PSQL_CMD"""
import json, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, setup = sys.argv[1:4]
psql = sys.argv[4].split()
s = json.load(open(setup))
c = s["course"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect())

def req(base, method, path, who, form=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Host": "127.0.0.1:3000",
         "X-Canvas-Test-Now": "2026-11-25T12:00:00Z", "X-Canvas-Test-Time-Frozen": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = opener.open(r, timeout=60)
        return resp.status, resp.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

def sql(q):
    return subprocess.run(psql + ["-At", "-c", q], capture_output=True, text=True, check=True).stdout

VOLATILE = {"id", "created_at", "updated_at", "module_id", "context_module_id", "html_url", "url", "publishable_id"}
def norm(o, ids=()):
    if isinstance(o, dict):
        return {k: ("<N>" if k in VOLATILE else norm(v)) for k, v in o.items()}
    if isinstance(o, list):
        return [norm(x) for x in o]
    return o

def parse(b):
    try:
        return json.loads(b)
    except ValueError:
        return b

same = diffs = 0
def report(label, ok, detail=""):
    global same, diffs
    if ok:
        same += 1
        print(f"OK   [{label}]")
    else:
        diffs += 1
        print(f"DIFF [{label}] {detail[:1500]}")

reads = [
    ("mastery_paths student", f"/api/v1/courses/{s['crc']}/modules/{s['mp']}/items?include[]=mastery_paths", "student"),
    ("mastery_paths other (ungraded)", f"/api/v1/courses/{s['crc']}/modules/{s['mp']}/items?include[]=mastery_paths", "other"),
    ("usage_rights student", f"/api/v1/courses/{c}/modules/{s['fm']}?include[]=items&include[]=content_details", "student"),
    ("usage_rights teacher module show", f"/api/v1/courses/{c}/modules/{s['fm']}?include[]=items&include[]=content_details", "teacher"),
    ("usage_rights teacher", f"/api/v1/courses/{c}/modules/{s['fm']}/items?include[]=content_details", "teacher"),
    ("seq locked quiz/topic student", f"/api/v1/courses/{c}/modules/{s['sq']}/items?include[]=content_details", "student"),
    ("public horizon index anon", f"/api/v1/courses/{s['h']}/modules", None),
    ("public horizon show anon", f"/api/v1/courses/{s['h']}/modules/{s['hm']}?include[]=items", None),
    ("non-public anon refused", f"/api/v1/courses/{c}/modules", None),
    ("files content_details student", f"/api/v1/courses/{c}/modules/{s['fm']}/items?include[]=content_details", "student"),
    ("quiz override/manual unlock student", f"/api/v1/courses/{c}/modules/{s['qm']}/items?include[]=content_details", "student"),
    ("CR pending target progression student", f"/api/v1/courses/{s['crc']}/modules/{s['pm']}/items?include[]=content_details", "student"),
    ("DA show hidden from student", f"/api/v1/courses/{c}/modules/{s['dm']}/items/{s['da_tag']}", "student"),
    ("DA show visible to other", f"/api/v1/courses/{c}/modules/{s['dm']}/items/{s['da_tag']}", "other"),
]
for label, path, who in reads:
    a = req(rails, "GET", path, who)
    b = req(rust, "GET", path, who)
    ok = a[0] == b[0] and parse(a[1]) == parse(b[1])
    report(label, ok, f"rails {a[0]} {a[1][:600]}\n  rust {b[0]} {b[1][:600]}")

# horizon item show as a student marks must_view (rows compared after each side)
path = f"/api/v1/courses/{s['h']}/modules/{s['hm']}/items/{s['hp_tag']}"
PROG = "SELECT context_module_id, user_id, workflow_state, requirements_met, current_position FROM context_module_progressions ORDER BY 1, 2"
sql("DELETE FROM context_module_progressions")
a = req(rails, "GET", path, "student"); ra = sql(PROG)
sql("DELETE FROM context_module_progressions")
b = req(rust, "GET", path, "student"); rb = sql(PROG)
report("horizon item show read_action", a[0] == b[0] and parse(a[1]) == parse(b[1]) and ra == rb,
       f"rails {a[0]} {ra!r} {a[1][:300]}\n  rust {b[0]} {rb!r} {b[1][:300]}")

writes = [
    ("API create tool preferred", "POST", "items", {"module_item[type]": "ExternalTool", "module_item[content_id]": s["tool"],
      "module_item[external_url]": "http://tool.example.com/x", "module_item[iframe][width]": "300", "module_item[iframe][height]": "200"}),
    ("API create tool unknown host", "POST", "items", {"module_item[type]": "ExternalTool", "module_item[content_id]": "0",
      "module_item[external_url]": "https://nowhere.example.org/a", "module_item[title]": "Nowhere"}),
    ("API create invalid completion requirement", "POST", "items", {"module_item[type]": "Assignment", "module_item[title]": "title",
      "module_item[content_id]": s["asg"], "module_item[completion_requirement][type]": "not a valid type"}),
    ("API update tool url other host", "PUT", "upd", {"module_item[external_url]": "https://elsewhere.example.net/z"}),
    ("API create tool exact url match", "POST", "items", {"module_item[type]": "ExternalTool",
      "module_item[external_url]": "http://tool.example.com/launch"}),
    ("API create tool query-subset match", "POST", "items", {"module_item[type]": "ExternalTool",
      "module_item[external_url]": "https://q.example.com/launch?b=2&a=1"}),
    ("API bulk create with invalid requirement", "POST", "items", {"module_items[][type]": "Assignment",
      "module_items[][content_id]": s["asg"], "module_items[][completion_requirement][type]": "bogus"}),
    ("API update invalid requirement", "PUT", "upd", {"module_item[title]": "renamed",
      "module_item[completion_requirement][type]": "bogus"}),
]
ROWS = ("SELECT position, title, content_type, content_id, url, workflow_state, link_settings::text "
        "FROM content_tags WHERE context_module_id = %s ORDER BY position, id")
for label, method, kind, form in writes:
    pa = f"/api/v1/courses/{c}/modules/{s['ma']}/items" + (f"/{s['ua']}" if kind == "upd" else "")
    pb = f"/api/v1/courses/{c}/modules/{s['mb']}/items" + (f"/{s['ub']}" if kind == "upd" else "")
    a = req(rails, method, pa, "teacher", form)
    b = req(rust, method, pb, "teacher", form)
    ja, jb = norm(parse(a[1])), norm(parse(b[1]))
    report(label, a[0] == b[0] and ja == jb, f"rails {a[0]} {json.dumps(ja)[:700]}\n  rust {b[0]} {json.dumps(jb)[:700]}")
ra, rb = sql(ROWS % s["ma"]), sql(ROWS % s["mb"])
report("API write rows (A vs B)", ra == rb, f"rails {ra!r}\n  rust {rb!r}")
print(f"\nSUMMARY: {same} of {same + diffs} identical ({diffs} diffs)")
