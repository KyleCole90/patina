#!/usr/bin/env python3
"""Gate 1 for wave 10 submissions-writes: submissions_api#update, update_anonymous,
and submissions#update web comment auto-posting (Rails vs Rust)."""
import http.cookiejar, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "5"))
SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
SETUP_RB = os.path.join(SCRIPT_DIR, "w10_setup.rb")

key = subprocess.run(
    ["docker", "exec", f"canvas-test-server-{SLOT}", "printenv", "ENCRYPTION_KEY"],
    capture_output=True, text=True, check=True,
).stdout.strip()

with open(SETUP_RB) as f:
    setup_src = f.read()

out = subprocess.run(
    [
        "docker", "exec", "-i",
        "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1",
        "-e", "ENCRYPTION_KEY=" + key,
        "-e", f"PARALLEL_INDEX={SLOT + 1}",
        "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}",
        f"canvas-test-server-{SLOT}", "bash", "-c",
        "cd /usr/src/app && bin/rails runner -",
    ],
    input=setup_src, capture_output=True, text=True,
)
if out.returncode != 0 or "SEED" not in out.stdout:
    print("Setup failed:", out.stdout, out.stderr, file=sys.stderr)
    sys.exit(1)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])

SESS = {}
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None

def login(unique_id):
    jar = http.cookiejar.CookieJar()
    op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect)
    h = {"Host": "www.example.com"}
    op.open(urllib.request.Request(RAILS + "/login/canvas", headers=h))
    csrf = urllib.parse.unquote(next(c.value for c in jar if c.name == "_csrf_token"))
    body = urllib.parse.urlencode({
        "authenticity_token": csrf,
        "pseudonym_session[unique_id]": unique_id,
        "pseudonym_session[password]": "asdfasdf1234",
    }).encode()
    try:
        op.open(urllib.request.Request(RAILS + "/login/canvas", data=body, headers=h))
    except urllib.error.HTTPError:
        pass
    csrf = urllib.parse.unquote(next(c.value for c in jar if c.name == "_csrf_token"))
    return "; ".join(f"{c.name}={c.value}" for c in jar), csrf

def req(base, method, path, tok, payload=None, is_json=True):
    h = {"Host": "www.example.com", "Accept": "application/json"}
    if tok.startswith("login:"):
        if tok not in SESS:
            SESS[tok] = login(tok[6:])
        h["Cookie"], h["X-CSRF-Token"] = SESS[tok]
        h["X-Requested-With"] = "XMLHttpRequest"
    else:
        h["Authorization"] = f"Bearer {tok}"
    data = None
    if payload is not None:
        if is_json:
            data = json.dumps(payload).encode()
            h["Content-Type"] = "application/json"
        else:
            data = urllib.parse.urlencode(payload).encode()
            h["Content-Type"] = "application/x-www-form-urlencoded"
    r = urllib.request.Request(base + path, data=data, method=method, headers=h)
    try:
        r = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        r = e
    loc = r.headers.get("location") or ""
    return r.status, r.headers.get("content-type"), re.sub(r"\d+", "N", loc), r.read()

def norm(body):
    try:
        v = json.loads(body.decode().removeprefix("while(1);"))
    except Exception:
        return body[:400]
    def walk(x, k=""):
        if isinstance(x, dict):
            return {kk: walk(vv, kk) for kk, vv in x.items()}
        if isinstance(x, list):
            return [walk(i, k) for i in x]
        if k in ("lti_user_id", "lti_id", "anonymous_id", "uuid", "group_comment_id"):
            return "RANDOM"
        if (k == "id" or k.endswith("_id")) and isinstance(x, (int, str)) and str(x).isdigit():
            return "ID"
        if isinstance(x, str) and re.match(r"\d{4}-\d\d-\d\dT", x):
            return "TIME"
        if isinstance(x, str):
            return re.sub(r"(rails|rust)(teach|stud|stud2|out)", r"\2", re.sub(r"\d+", "N", x)) if ("/" in x or "rails" in x or "rust" in x) else x
        return x
    return walk(v)

def cases(s):
    c, st, cl = s["course"], s["student"], s["c_late"]
    tt, sw, ow = s["ttok"], s["stok"], s["otok"]
    tw = "login:" + s["tlogin"]
    api = lambda cid, aid, uid=st, q="": f"/api/v1/courses/{cid}/assignments/{aid}/submissions/{uid}.json{q}"
    anon = lambda aid, aid_s: f"/api/v1/courses/{c}/assignments/{aid}/anonymous_submissions/{aid_s}.json"
    return [
        ("grade points", "PUT", api(c, s["pts"]), tt, {"submission": {"posted_grade": "8.5"}}, True),
        ("regrade points (version)", "PUT", api(c, s["pts"]), tt, {"submission": {"posted_grade": "9"}}, True),
        ("clear grade", "PUT", api(c, s["pts"]), tt, {"submission": {"posted_grade": ""}}, True),
        ("grade letter B", "PUT", api(c, s["letter"]), tt, {"submission": {"posted_grade": "B"}}, True),
        ("grade percent", "PUT", api(c, s["pct"]), tt, {"submission": {"posted_grade": "85%"}}, True),
        ("grade pass_fail complete", "PUT", api(c, s["pf"]), tt, {"submission": {"posted_grade": "complete"}}, True),
        ("grade pass_fail invalid mid", "PUT", api(c, s["pf"]), tt, {"submission": {"posted_grade": "5"}}, True),
        ("numeric scheme prefer points", "PUT", api(c, s["num_letter"]), tt, {"submission": {"posted_grade": "5"}, "prefer_points_over_scheme": True}, True),
        ("numeric scheme match key", "PUT", api(c, s["num_letter"]), tt, {"submission": {"posted_grade": "5"}}, True),
        ("excuse assignment", "PUT", api(c, s["pts"]), tt, {"submission": {"excuse": "1"}}, True),
        ("unexcuse assignment", "PUT", api(c, s["pts"]), tt, {"submission": {"excuse": "0"}}, True),
        ("grade and excuse 400", "PUT", api(c, s["pts"]), tt, {"submission": {"posted_grade": "8", "excuse": True}}, True),
        ("status missing", "PUT", api(c, s["pts"]), tt, {"submission": {"late_policy_status": "missing"}}, True),
        ("status late+override", "PUT", api(c, s["pts"]), tt, {"submission": {"late_policy_status": "late", "seconds_late_override": 259200}}, True),
        ("status custom", "PUT", api(c, s["pts"]), tt, {"submission": {"custom_grade_status_id": str(s["custom_status"])}}, True),
        ("status clear", "PUT", api(c, s["pts"]), tt, {"submission": {"late_policy_status": None}}, True),
        ("sticker trophy", "PUT", api(c, s["pts"]), tt, {"submission": {"sticker": "trophy"}}, True),
        ("grade + comment", "PUT", api(c, s["pts"]), tt, {"submission": {"posted_grade": "10"}, "comment": {"text_comment": "great job"}}, True),
        ("group grade + include group", "PUT", api(c, s["group_asg"], s["student2"], "?include[]=group"), tt, {"submission": {"posted_grade": "7.5"}}, True),
        ("late policy deduction", "PUT", api(cl, s["late_asg"]), tt, {"submission": {"posted_grade": "90"}}, True),
        ("anonymous update grade", "PUT", anon(s["anon_asg"], s["anon_id"]), tt, {"submission": {"posted_grade": "B"}}, True),
        ("anonymous update sticker", "PUT", anon(s["anon_asg"], s["anon_id"]), tt, {"submission": {"sticker": "star"}}, True),
        ("checkpoint grade reply_to_topic", "PUT", api(c, s["cp_asg"], st, "?include[]=visibility&include[]=sub_assignment_submissions"), tt, {"submission": {"posted_grade": "8"}, "sub_assignment_tag": "reply_to_topic"}, True),
        ("checkpoint missing tag 400", "PUT", api(c, s["cp_asg"]), tt, {"submission": {"posted_grade": "8"}}, True),
        ("web comment auto-post", "POST", f"/courses/{c}/assignments/{s['auto_unposted']}/submissions/{st}", tw, {"_method": "PUT", "submission[assignment_id]": s["auto_unposted"], "submission[group_comment]": "0", "submission[comment]": "auto post comment", "submission[draft_comment]": "false"}, False),
        # Refused / auth error cases
        ("refused student grading", "PUT", api(c, s["pts"]), sw, {"submission": {"posted_grade": "10"}}, True),
        ("refused outsider grading", "PUT", api(c, s["pts"]), ow, {"submission": {"posted_grade": "10"}}, True),
        ("refused deleted submission", "PUT", api(c, s["del_asg"]), tt, {"submission": {"posted_grade": "10"}}, True),
        ("refused unpublished asg", "PUT", api(c, s["unpub"]), tt, {"submission": {"posted_grade": "10"}}, True),
    ]

ok = 0
rc, uc = cases(seed["rails"]), cases(seed["rust"])
for (name, m, p, t, f, j), (_, m2, p2, t2, f2, j2) in zip(rc, uc):
    a, b = req(RAILS, m, p, t, f, j), req(RUST, m2, p2, t2, f2, j2)
    na, nb = (a[0], a[1], a[2], norm(a[3])), (b[0], b[1], b[2], norm(b[3]))
    same = na == nb
    ok += same
    print(("SAME " if same else "DIFF ") + name, a[0], b[0])
    if not same:
        ja, jb = json.dumps(na, sort_keys=True, default=str), json.dumps(nb, sort_keys=True, default=str)
        i = next((i for i in range(min(len(ja), len(jb))) if ja[i] != jb[i]), min(len(ja), len(jb)))
        print("  rails:", ja[max(0, i - 250):i + 500])
        print("  rust: ", jb[max(0, i - 250):i + 500])
print(f"{ok} of {len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
