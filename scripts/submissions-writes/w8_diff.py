#!/usr/bin/env python3
"""Gate 1 for wave 8 submissions-writes: POST `_method=PUT` routes
(submissions#update web comment, read/:item, reassign), Rails vs Rust.
Each server gets its own identical seeded world; ids, timestamps and
names that embed the seed tag are normalized before diffing."""
import json, os, re, subprocess, sys, urllib.request, urllib.error, urllib.parse
RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "5"))
key = subprocess.run(["docker", "exec", f"canvas-test-server-{SLOT}", "printenv", "ENCRYPTION_KEY"], capture_output=True, text=True).stdout.strip()
out = subprocess.run(["docker", "exec", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", "ENCRYPTION_KEY=" + key, "-e", f"PARALLEL_INDEX={SLOT+1}",
    "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
    "cd /usr/src/app && bin/rails runner rust/scripts/submissions-writes/w8_setup.rb"], capture_output=True, text=True)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])

import http.cookiejar
SESS = {}
def login(unique_id):
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect)
    h = {"Host": "www.example.com"}
    op.open(urllib.request.Request(RAILS + "/login/canvas", headers=h))
    csrf = urllib.parse.unquote(next(c.value for c in jar if c.name == "_csrf_token"))
    body = urllib.parse.urlencode({"authenticity_token": csrf, "pseudonym_session[unique_id]": unique_id,
                                   "pseudonym_session[password]": "asdfasdf1234"}).encode()
    try:
        op.open(urllib.request.Request(RAILS + "/login/canvas", data=body, headers=h))
    except urllib.error.HTTPError:
        pass
    csrf = urllib.parse.unquote(next(c.value for c in jar if c.name == "_csrf_token"))
    return "; ".join(f"{c.name}={c.value}" for c in jar), csrf
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None

def req(base, method, path, tok, form=None, accept="application/json"):
    data = urllib.parse.urlencode(form).encode() if form is not None else None
    h = {"Host": "www.example.com", "Accept": accept}
    if tok.startswith("login:"):
        if tok not in SESS:
            SESS[tok] = login(tok[6:])
        h["Cookie"], h["X-CSRF-Token"] = SESS[tok]
        h["X-Requested-With"] = "XMLHttpRequest"
    else:
        h["Authorization"] = f"Bearer {tok}"
    if data is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
    r = urllib.request.Request(base + path, data=data, method=method, headers=h)
    try:
        r = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        r = e
    loc = r.headers.get("location") or ""
    return r.status, r.headers.get("content-type"), re.sub(r"\d+", "N", loc), r.read()

def norm(body, s):
    try:
        v = json.loads(body.decode().removeprefix("while(1);"))
    except Exception:
        return body[:400]
    def walk(x, k=""):
        if isinstance(x, dict):
            return {kk: walk(vv, kk) for kk, vv in x.items()}
        if isinstance(x, list):
            return [walk(i, k) for i in x]
        if k in ("lti_user_id", "lti_id", "anonymous_id", "uuid"):
            return "RANDOM"
        if (k == "id" or k.endswith("_id")) and isinstance(x, (int, str)) and str(x).isdigit():
            return "ID"
        if isinstance(x, str) and re.match(r"\d{4}-\d\d-\d\dT", x):
            return "TIME"
        if isinstance(x, str):
            return re.sub(r"(rails|rust)(teach|stud|out)", r"\2", re.sub(r"\d+", "N", x)) if "/" in x or "rails" in x or "rust" in x else x
        return x
    return walk(v)

def cases(s):
    c, st = s["course"], s["student"]
    tw, sw, ow = "login:" + s["tlogin"], "login:" + s["slogin"], "login:" + s["ologin"]
    sub = lambda a: f"/courses/{c}/assignments/{s[a]}/submissions/{st}"
    cm = lambda a, extra={}: {"_method": "PUT", "submission[assignment_id]": s[a], "submission[group_comment]": "0",
                              "submission[comment]": "nice work", "submission[draft_comment]": "false", **extra}
    return [
        ("comment posted again", "POST", sub("posted"), tw, cm("posted", {"submission[comment]": "second"})),
        ("comment posted", "POST", sub("posted"), tw, cm("posted")),
        ("comment manual hidden", "POST", sub("manual"), tw, cm("manual")),
        ("comment unsubmitted", "POST", sub("unsub"), tw, cm("unsub")),
        ("comment draft posted", "POST", sub("posted"), tw, cm("posted", {"submission[comment]": "draft", "submission[draft_comment]": "true"})),
        ("comment draft manual", "POST", sub("manual"), tw, cm("manual", {"submission[comment]": "draft", "submission[draft_comment]": "true"})),
        ("comment with id+attempt", "POST", sub("posted"), tw, cm("posted", {"submission[comment]": "third", "submission[id]": "1", "submission[attempt]": "1"})),
        ("comment outsider", "POST", sub("posted"), ow, cm("posted")),
        ("comment no _method", "POST", sub("posted"), tw, {"submission[comment]": "x"}),
        ("comment student self", "POST", sub("posted"), sw, cm("posted")),
        ("read rubric", "POST", f"/api/v1/courses/{c}/assignments/{s['posted']}/submissions/{st}/read/rubric", s["stok"], {"_method": "PUT"}),
        ("read comment", "POST", f"/api/v1/courses/{c}/assignments/{s['posted']}/submissions/{st}/read/comment", s["stok"], {"_method": "PUT"}),
        ("read rubric outsider", "POST", f"/api/v1/courses/{c}/assignments/{s['posted']}/submissions/{st}/read/rubric", s["otok"], {"_method": "PUT"}),
        ("read rubric outsider PUT", "PUT", f"/api/v1/courses/{c}/assignments/{s['posted']}/submissions/{st}/read/rubric", s["otok"], {}),
        ("reassign", "POST", sub("posted") + "/reassign", tw, {"_method": "PUT"}),
        ("reassign no due date", "POST", sub("manual") + "/reassign", tw, {"_method": "PUT"}),
        ("reassign student", "POST", sub("posted") + "/reassign", sw, {"_method": "PUT"}),
    ]
ok = 0
rc, uc = cases(seed["rails"]), cases(seed["rust"])
for (name, m, p, t, f), (_, m2, p2, t2, f2) in zip(rc, uc):
    a, b = req(RAILS, m, p, t, f), req(RUST, m2, p2, t2, f2)
    na, nb = (a[0], a[1], a[2], norm(a[3], seed["rails"])), (b[0], b[1], b[2], norm(b[3], seed["rust"]))
    same = na == nb
    ok += same
    print(("SAME " if same else "DIFF ") + name, a[0], b[0])
    if not same:
        ja, jb = json.dumps(na, default=str), json.dumps(nb, default=str)
        i = next((i for i in range(min(len(ja), len(jb))) if ja[i] != jb[i]), min(len(ja), len(jb)))
        print("  rails:", ja[max(0, i - 300):i + 600]); print("  rust: ", jb[max(0, i - 300):i + 600])
print(f"{ok} of {len(rc)} identical")
