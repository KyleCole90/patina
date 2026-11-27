#!/usr/bin/env python3
"""Gate 1 for wave 11 target 3: submission_comments web update/destroy, POST override,
trailing-slash PUT, media comment, and provisional grading."""
import http.cookiejar, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "5"))
SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
SETUP_RB = os.path.join(SCRIPT_DIR, "w11_comments_setup.rb")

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
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, resp.read()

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
        if k in ("lti_user_id", "lti_id", "anonymous_id", "uuid", "group_comment_id", "media_id", "media_comment_id", "avatar_path"):
            return "RANDOM"
        if (k == "id" or k.endswith("_id")) and isinstance(x, (int, str)) and str(x).isdigit():
            return "ID"
        if isinstance(x, str) and re.match(r"\d{4}-\d\d-\d\dT", x):
            return "TIME"
        if isinstance(x, str):
            s = re.sub(r"entryId=[^&\"]+", "entryId=M", x)
            s = re.sub(r"(rails|rust)(teach|stud|stud2)", r"\2", s)
            if "/" in s or "rails" in x or "rust" in x:
                s = re.sub(r"\d+", "N", s)
            return s
        return x
    return walk(v)

def cases(s):
    c, a, ma, mo = s["course"], s["asg"], s["media_asg"], s["mod_asg"]
    st, st2 = s["student"], s["student2"]
    tt, sk = s["ttok"], s["stok"]
    tw = "login:" + s["tlogin"]
    sw = "login:" + s["slogin"]
    return [
        ("PATCH web draft edit", "PATCH", f"/submission_comments/{s['c_draft_edit']}", tw, {"submission_comment": {"comment": "draft1 edited"}}, True),
        ("PATCH web draft publish", "PATCH", f"/submission_comments/{s['c_draft_pub']}", tw, {"submission_comment": {"draft": False, "comment": "now published"}}, True),
        ("POST _method=delete web comment", "POST", f"/submission_comments/{s['c_del_post']}", tw, {"_method": "delete"}, False),
        ("DELETE web comment", "DELETE", f"/submission_comments/{s['c_del_http']}", tw, None, True),
        ("PATCH web comment refused student", "PATCH", f"/submission_comments/{s['c_refused']}", sw, {"submission_comment": {"comment": "hack"}}, True),
        ("DELETE web comment refused student", "DELETE", f"/submission_comments/{s['c_refused']}", sw, None, True),
        ("PUT trailing slash allowed", "PUT", f"/api/v1/courses/{c}/assignments/{a}/submissions/{st}/", tt, {"submission": {"posted_grade": "10"}}, True),
        ("PUT trailing slash refused student", "PUT", f"/api/v1/courses/{c}/assignments/{a}/submissions/{st}/", sk, {"submission": {"posted_grade": "10"}}, True),
        ("PUT API media comment", "PUT", f"/api/v1/courses/{c}/assignments/{ma}/submissions/{st}.json", tt, {"comment": {"media_comment_id": s["media_id"], "media_comment_type": "audio"}}, True),
        ("PUT API comment file_ids allowed", "PUT", f"/api/v1/courses/{c}/assignments/{a}/submissions/{st}.json", tt, {"comment": {"file_ids": [s["att_ok"]]}}, True),
        ("PUT API comment file_ids refused", "PUT", f"/api/v1/courses/{c}/assignments/{a}/submissions/{st}.json", tt, {"comment": {"file_ids": [s["att_bad"]]}}, True),
        ("PUT API provisional grade + comment", "PUT", f"/api/v1/courses/{c}/assignments/{mo}/submissions/{st}.json", tt, {"submission": {"posted_grade": "95", "provisional": True}, "comment": {"text_comment": "strong work"}}, True),
        ("POST web moderated provisional comment", "POST", f"/courses/{c}/assignments/{mo}/submissions/{st}", tw, {"_method": "put", "submission[comment]": "web prov cmt", "submission[provisional]": "true"}, False),
        ("PUT API provisional grade no sub", "PUT", f"/api/v1/courses/{c}/assignments/{mo}/submissions/{st2}.json", tt, {"submission": {"posted_grade": "0", "provisional": True}, "comment": {"text_comment": "you slacker"}}, True),
        ("PUT API rubric_assessment valid", "PUT", f"/api/v1/courses/{c}/assignments/{s['rub_asg']}/submissions/{st}.json", tt, {"rubric_assessment": {"crit1": {"points": 7}, "crit2": {"points": 2, "comments": "Rock on"}}}, True),
        ("PUT API rubric_assessment invalid 400", "PUT", f"/api/v1/courses/{c}/assignments/{s['rub_asg']}/submissions/{st2}.json", tt, {"rubric_assessment": {"crit42": {"points": 7}}}, True),
        ("PUT API rubric_assessment soft-deleted", "PUT", f"/api/v1/courses/{c}/assignments/{s['rub_del_asg']}/submissions/{st}.json", tt, {"rubric_assessment": {"crit1": {"points": 7}}}, True),
    ]

rc = cases(seed["rails"])
sc = cases(seed["rust"])
ok = 0
for (name, m, rp, rt, rbody, isj), (_, _, sp, st, sbody, _) in zip(rc, sc):
    rs, rb = req(RAILS, m, rp, rt, rbody, isj)
    ss, sb = req(RUST, m, sp, st, sbody, isj)
    rn, sn = norm(rb), norm(sb)
    if (rs, rn) == (ss, sn):
        ok += 1
        print(f"OK   {name} ({rs})")
    else:
        print(f"DIFF {name}: status {rs} vs {ss}")
        print("  RAILS:", json.dumps(rn, sort_keys=True)[:600])
        print("  RUST: ", json.dumps(sn, sort_keys=True)[:600])

print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
