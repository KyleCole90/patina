#!/usr/bin/env python3
"""Gate 1 for gradebooks#submissions_zip_upload, the urlencoded attachment_id
form the reupload dialog posts. Each server posts to its own assignment;
the redirect, flash and the Progress and job rows are compared."""
import http.cookiejar, json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
RAILS, RUST, setup = sys.argv[1:4]
s = json.load(open(setup))
SLOT = 8
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
def login(base, uid):
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect)
    h = {"Host": "www.example.com"}
    op.open(urllib.request.Request(base + "/login/canvas", headers=h))
    csrf = urllib.parse.unquote(next(c.value for c in jar if c.name == "_csrf_token"))
    body = urllib.parse.urlencode({"authenticity_token": csrf, "pseudonym_session[unique_id]": uid,
                                   "pseudonym_session[password]": "asdfasdf1234"}).encode()
    try: op.open(urllib.request.Request(base + "/login/canvas", data=body, headers=h))
    except urllib.error.HTTPError: pass
    return op, jar
def post(base, who, asg, form, token=True):
    op, jar = login(base, s[who])
    if token:
        form = dict(form, authenticity_token=urllib.parse.unquote(next(c.value for c in jar if c.name == "_csrf_token")))
    r = urllib.request.Request(f"{base}/courses/{s['course']}/gradebook/submissions_upload/{asg}",
                               data=urllib.parse.urlencode(form).encode(),
                               headers={"Host": "www.example.com", "Content-Type": "application/x-www-form-urlencoded", "Accept": "text/html"})
    try: resp = op.open(r)
    except urllib.error.HTTPError as e: resp = e
    loc = re.sub(r"\d+", "N", resp.headers.get("location") or "")
    flash = sorted(c.name for c in jar if c.name.startswith("flash") or c.name == "_normandy_session")
    return resp.status, loc, re.sub(rb"\d+", b"N", resp.read())[:300]
cases = [
    ("own attachment", "teacher", "att", True),
    ("second upload", "teacher", "att2", True),
    ("foreign attachment", "teacher", "foreign_att", True),
    ("no csrf token", "teacher", "att", False),
    ("student refused", "student", "att", True),
]
ok = 0
for label, who, key, token in cases:
    out = []
    for side, base in (("rails", RAILS), ("rust", RUST)):
        att = s["foreign_att"] if key == "foreign_att" else s[side][key]
        try:
            out.append(post(base, who, s[side]["asg"], {"attachment_id": att}, token))
        except Exception as e:
            out.append(("ERR", repr(e)))
    if out[0] == out[1]: ok += 1; print(f"PASS {label}: {out[1][:2]}")
    else: print(f"FAIL {label}:\n  rails={out[0]}\n  rust ={out[1]}")
v = subprocess.run(["docker", "exec", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT+1}",
    "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
    "cd /usr/src/app && bin/rails runner rust/scripts/files-submissions-lti/zip_verify.rb '" +
    json.dumps({"rails": s["rails"]["asg"], "rust": s["rust"]["asg"]}) + "'"], capture_output=True, text=True).stdout
rows = json.loads(v.split("VERIFY", 1)[1].strip().splitlines()[0])
total = len(cases) + 1
if rows["rails"] == rows["rust"]: ok += 1; print(f"PASS rows: {len(rows['rust']['progress'])} progress, {len(rows['rust']['jobs'])} jobs")
else: print("FAIL rows:\n  rails=" + json.dumps(rows["rails"]) + "\n  rust =" + json.dumps(rows["rust"]))
print(f"\nResult: {ok}/{total} identical")
sys.exit(0 if ok == total else 1)
