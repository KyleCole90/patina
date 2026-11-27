#!/usr/bin/env python3
"""Gate 1 for wave 11 target 2: submissions#create API & web (submit_homework)."""
import http.cookiejar, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "5"))
SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
SETUP_RB = os.path.join(SCRIPT_DIR, "w11_submit_setup.rb")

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

def req(base, path, tok, payload, accept="application/json", is_json=True):
    op = urllib.request.build_opener(NoRedirect)
    h = {"Host": "www.example.com", "Accept": accept}
    if tok.startswith("login:"):
        if tok not in SESS:
            SESS[tok] = login(tok[6:])
        h["Cookie"], h["X-CSRF-Token"] = SESS[tok]
        if accept == "application/json":
            h["X-Requested-With"] = "XMLHttpRequest"
    else:
        h["Authorization"] = f"Bearer {tok}"
    if is_json:
        data = json.dumps(payload).encode()
        h["Content-Type"] = "application/json"
    else:
        data = urllib.parse.urlencode(payload).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    r = urllib.request.Request(base + path, data=data, method="POST", headers=h)
    try:
        resp = op.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    loc = resp.headers.get("location") or ""
    loc_norm = re.sub(r"\d+", "N", loc)
    return resp.status, loc_norm, resp.read()

def norm(body):
    txt = body.decode(errors="replace")
    if txt.startswith("<html><body>You are being"):
        return re.sub(r"\d+", "N", txt)
    try:
        v = json.loads(txt.removeprefix("while(1);"))
    except Exception:
        return txt[:400]
    def walk(x, k=""):
        if isinstance(x, dict):
            return {kk: walk(vv, kk) for kk, vv in x.items()}
        if isinstance(x, list):
            return [walk(i, k) for i in x]
        if k in ("lti_user_id", "lti_id", "anonymous_id", "uuid", "group_comment_id", "media_id", "media_comment_id", "media_entry_id"):
            return "RANDOM"
        if (k == "id" or k.endswith("_id")) and isinstance(x, (int, str)) and str(x).isdigit():
            return "ID"
        if isinstance(x, str) and re.match(r"\d{4}-\d\d-\d\dT", x):
            return "TIME"
        if isinstance(x, str):
            s = re.sub(r"verifier=[^&\"]+", "verifier=V", x)
            s = re.sub(r"entryId=[^&\"]+", "entryId=M", s)
            s = re.sub(r"(rails|rust)(teach|stud|stud2)", r"\2", s)
            if "/" in s or "rails" in x or "rust" in x:
                s = re.sub(r"\d+", "N", s)
            return s
        return x
    return walk(v)

def cases(s):
    c, sec = s["course"], s["section"]
    st, st2 = s["student"], s["student2"]
    tt, sk, sk2 = s["ttok"], s["stok"], s["stok2"]
    sw = "login:" + s["slogin"]
    api = lambda aid: f"/api/v1/courses/{c}/assignments/{aid}/submissions"
    web = lambda aid: f"/courses/{c}/assignments/{aid}/submissions"
    return [
        ("API online_url basic", api(s["url_asg"]), sk, {"submission": {"submission_type": "online_url", "url": "www.example.com/a/b?q=1"}}, "application/json", True),
        ("API online_url via section", f"/api/v1/sections/{sec}/assignments/{s['url_asg']}/submissions", sk, {"submission": {"submission_type": "online_url", "url": "www.example.com/s"}}, "application/json", True),
        ("API online_url with comment", api(s["url_asg"]), sk, {"comment": {"text_comment": "ohai teacher"}, "submission": {"submission_type": "online_url", "url": "http://www.example.com/c"}}, "application/json", True),
        ("API online_url invalid ftp", api(s["url_asg"]), sk, {"submission": {"submission_type": "online_url", "url": "ftp://ftp.example.com/a/b"}}, "application/json", True),
        ("API online_url teacher for student + submitted_at", api(s["url_asg"]), tt, {"submission": {"submission_type": "online_url", "url": "www.example.com", "user_id": st, "submitted_at": "2026-11-26T00:00:00Z"}}, "application/json", True),
        ("API online_url refused other student", api(s["url_asg"]), sk2, {"submission": {"submission_type": "online_url", "url": "www.example.com", "user_id": st}}, "application/json", True),
        ("API online_url refused teacher self", api(s["url_asg"]), tt, {"submission": {"submission_type": "online_url", "url": "www.example.com"}}, "application/json", True),
        ("API online_text_entry sanitize", api(s["text_asg"]), sk, {"submission": {"submission_type": "online_text_entry", "body": "<p>This is <i>some</i> text. The <script src='evil.com'></script> sanitization will take effect.</p>"}}, "application/json", True),
        ("API online_upload copy + keep", api(s["upload_asg"]), sk, {"submission": {"submission_type": "online_upload", "file_ids": [s["att_sub_folder"], s["att_unfiled"]]}}, "application/json", True),
        ("API online_upload foreign file 400", api(s["upload_asg"]), sk, {"submission": {"submission_type": "online_upload", "file_ids": [s["att_other"]]}}, "application/json", True),
        ("API media_recording", api(s["media_asg"]), sk, {"submission": {"submission_type": "media_recording", "media_comment_id": s["media_id"], "media_comment_type": "audio"}}, "application/json", True),
        ("API student_annotation", api(s["ann_asg"]), sk, {"submission": {"submission_type": "student_annotation", "annotatable_attachment_id": s["ann_att"]}}, "application/json", True),
        ("API group submission + group comment", api(s["grp_asg"]), sk, {"comment": {"text_comment": "Group msg!"}, "submission": {"submission_type": "online_url", "url": "www.example.com/g", "group_comment": True}}, "application/json", True),
        ("API group submission + individual comment", api(s["grp_asg"]), sk, {"submission": {"submission_type": "online_url", "url": "www.example.com/g2", "comment": "Solo msg!", "group_comment": False}}, "application/json", True),
        ("WEB HTML online_text_entry redirect", web(s["text_asg"]), sw, {"submission[submission_type]": "online_text_entry", "submission[body]": "<p>Hello web</p>"}, "text/html", False),
        ("WEB HTML late online_text_entry redirect", web(s["late_asg"]), sw, {"submission[submission_type]": "online_text_entry", "submission[body]": "<p>Late web</p>"}, "text/html", False),
        ("WEB JSON should_redirect_to_assignment", web(s["grp_upload_asg"]), sw, {"should_redirect_to_assignment": "1", "submission[submission_type]": "online_upload", "submission[attachment_ids]": str(s["att_grp_web"])}, "application/json", False),
        ("WEB JSON as_json response", web(s["text_asg"]), sw, {"submission[submission_type]": "online_text_entry", "submission[body]": "<p>JSON web</p>"}, "application/json", False),
    ]

rc = cases(seed["rails"])
sc = cases(seed["rust"])
ok = 0
for (name, rp, rt, rbody, acc, isj), (_, sp, st, sbody, _, _) in zip(rc, sc):
    rs, rloc, rb = req(RAILS, rp, rt, rbody, acc, isj)
    ss, sloc, sb = req(RUST, sp, st, sbody, acc, isj)
    rn, sn = norm(rb), norm(sb)
    if (rs, rloc, rn) == (ss, sloc, sn):
        ok += 1
        print(f"OK   {name} ({rs} loc={rloc})")
    else:
        print(f"DIFF {name}: status {rs} vs {ss}, loc {rloc!r} vs {sloc!r}")
        if rn != sn:
            print("  RAILS:", json.dumps(rn, sort_keys=True)[:600] if not isinstance(rn, str) else rn[:400])
            print("  RUST: ", json.dumps(sn, sort_keys=True)[:600] if not isinstance(sn, str) else sn[:400])

print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)
