#!/usr/bin/env python3
"""Gate 1 for w12 quizzes: quiz score updates (web POST submissions/:id, API PUT submissions/:id).
Sends each case to Rails (rails twin) and Rust (rust twin), diffs status/location/body,
then dumps every row the submit touches for both twins and diffs them with ids normalized.
Usage: submit_diff.py RAILS_URL RUST_URL"""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
SERVER = f"canvas-test-server-{SLOT}"


def runner(script, env=None):
    args = ["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1",
            "-e", f"PARALLEL_INDEX={SLOT + 1}", "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}"]
    for k, v in (env or {}).items():
        args += ["-e", f"{k}={v}"]
    args += [SERVER, "bash", "-c", "cd /usr/src/app && bin/rails runner -"]
    out = subprocess.run(args, input=open(os.path.join(HERE, script)).read(), capture_output=True, text=True)
    return out.stdout, out.stderr


so, se = runner("scores_setup.rb")
if "SEED" not in so:
    print("setup failed", so[-2000:], se[-3000:], file=sys.stderr)
    sys.exit(2)
seed = json.loads(so.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=3)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


OPENER = urllib.request.build_opener(NoRedirect)


def send(base, method, path, pseudonym, form=None, accept="text/html", json_body=None):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1"}
    if pseudonym:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    if json_body is not None:
        data = json.dumps(json_body).encode()
        h["Content-Type"] = "application/json"
    r = urllib.request.Request(base + path, data=data, method=method, headers=h)
    try:
        resp = OPENER.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, resp.headers.get("location") or "", resp.read().decode(errors="replace")


def cases(s):
    c, q, (q0, q1) = s["course"], s["quiz"], s["qids"]
    qs = s["qs"]
    web = lambda i, form, who=None: ("POST", f"/courses/{c}/quizzes/{q}/submissions/{qs[i]}", who or s["teacher"], {"_method": "put", **form})
    api = lambda i, body: ("PUT", f"/api/v1/courses/{c}/quizzes/{q}/submissions/{qs[i]}", s["teacher"], None, body)
    return [
        ("student refused", *web(0, {f"question_score_{q1}": "5"}, s["student"])),
        ("web score + comment + fudge", *web(0, {f"question_score_{q1}": "4", f"question_comment_{q1}": "Nice", "fudge_points": "0.5", "submission_version_number": "1"})),
        ("api score + comment + fudge", *api(1, {"quiz_submissions": [{"attempt": 1, "fudge_points": 1, "questions": {str(q1): {"score": 3, "comment": "ok"}}}]})),
        ("web blank score -> pending", *web(2, {f"question_score_{q1}": ""})),
        ("api invalid attempt", *api(1, {"quiz_submissions": [{"attempt": 9, "fudge_points": 1}]})),
    ]


def norm_text(t, idmap):
    t = re.sub(r"\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d+)?( ?(Z|UTC|[+-]\d\d:?\d\d))?", "T", t)
    for k in sorted(idmap, key=lambda x: -len(str(x))):
        t = re.sub(rf"(?<![\d.]){k}(?![\d])", idmap[k], t)
    t = re.sub(r"[0-9a-f]{40,64}", "HEX", t)
    return t


def norm(v, idmap):
    if isinstance(v, dict):
        return {norm_text(k, idmap): ("RAND" if k in ("validation_token", "lti_id", "anonymous_id", "uuid") and v[k] else norm(x, idmap)) for k, x in v.items()}
    if isinstance(v, list):
        return [norm(x, idmap) for x in v]
    if isinstance(v, bool) or v is None:
        return v
    if isinstance(v, int):
        return idmap.get(v, v)
    if isinstance(v, str):
        return norm_text(v, idmap)
    return v


def idmap_for(s, dump):
    m = {s["course"]: "COURSE", s["quiz"]: "QUIZ", s["teacher_user"]: "TEACHER"}
    for i, u in enumerate(s["users"]):
        m[u] = f"STUDENT{i}"
    for i, x in enumerate(s["qs"]):
        m[x] = f"QS{i}"
    for i, x in enumerate(s["qids"]):
        m[x] = f"QQ{i}"
    for r in dump["submissions"]:
        m[r["id"]] = "SUB_" + m.get(r["user_id"], str(r["user_id"]))
        m.setdefault(r["assignment_id"], "ASG")
    for i, r in enumerate(dump["scores"]):
        m.setdefault(r["enrollment_id"], f"ENR{i}")
        m.setdefault(r["id"], f"SCORE{i}")
    for r in dump["quiz_submissions"]:
        if r.get("quiz_version"):
            pass
    return m


KEEP = {"id", "user_id", "quiz_id", "submission_id", "quiz_submission_id", "question_id", "assignment_id", "enrollment_id", "grader_id"}


def strip_ids(v, idmap):
    if isinstance(v, dict):
        out = {}
        for k, x in v.items():
            if (k.lstrip(":") == "id" or k.endswith("_id")) and isinstance(x, int) and not isinstance(x, bool):
                if k.lstrip(":") in KEEP and x in idmap:
                    out[k] = idmap[x]
                elif k.lstrip(":") in KEEP and -x in idmap:
                    out[k] = "-" + idmap[-x]
                else:
                    out[k] = "ID"
            else:
                out[k] = strip_ids(x, idmap)
        return out
    if isinstance(v, list):
        return [strip_ids(x, idmap) for x in v]
    return v


def norm_body(b):
    try:
        b = json.dumps(json.loads(b), sort_keys=True)
    except Exception:
        pass
    if b.lstrip().startswith("<!DOCTYPE"):
        return "HTML"
    b = re.sub(r"[0-9a-f]{40,64}", "HEX", b)
    b = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "T", b)
    b = re.sub(r"\d+", "N", b)
    return b[:3000]


rc, sc = cases(seed["rails"]), cases(seed["rust"])
ok = total = 0
for rcase, scase in zip(rc, sc):
    name, m, rp, rw, rf = rcase[:5]
    _, _, sp, sw, sf = scase[:5]
    rj = rcase[5] if len(rcase) > 5 else None
    sj = scase[5] if len(scase) > 5 else None
    total += 1
    acc = "application/json" if rj is not None else "text/html"
    r = send(RAILS, m, rp, rw, form=rf, accept=acc, json_body=rj)
    s = send(RUST, m, sp, sw, form=sf, accept=acc, json_body=sj)
    rn = (r[0], re.sub(r"\d+", "N", r[1]), norm_body(r[2]))
    sn = (s[0], re.sub(r"\d+", "N", s[1]), norm_body(s[2]))
    if rn == sn:
        ok += 1
        print(f"OK   {name} {r[0]} {rn[1]}")
    else:
        print(f"DIFF {name}\n  rails {rn}\n  rust  {sn}")

dumps = {}
for side in ("rails", "rust"):
    o, e = runner("scores_dump.rb", {"COURSE_ID": seed[side]["course"], "SINCE": NOW})
    if "DUMP" not in o:
        print("dump failed", e[-2000:])
        sys.exit(2)
    d = json.loads(o.split("DUMP", 1)[1].strip().splitlines()[0])
    m = idmap_for(seed[side], d)
    dumps[side] = norm(strip_ids(d, m), m)
for k in dumps["rails"]:
    total += 1
    a, b = dumps["rails"][k], dumps["rust"][k]
    if isinstance(a, list) and isinstance(b, list):
        a = sorted(a, key=lambda x: json.dumps(x, sort_keys=True))
        b = sorted(b, key=lambda x: json.dumps(x, sort_keys=True))
    if a == b:
        ok += 1
        print(f"OK   table {k}")
    else:
        print(f"DIFF table {k}")
        ja, jb = json.dumps(a, indent=1, sort_keys=True).splitlines(), json.dumps(b, indent=1, sort_keys=True).splitlines()
        import difflib
        for line in list(difflib.unified_diff(ja, jb, "rails", "rust", lineterm="", n=1))[:80]:
            print("   ", line)
if os.environ.get("SHOW_RAILS"):
    open("/tmp/w12q-rails-dump.json","w").write(json.dumps(dumps["rails"], indent=1))
print(f"\n{ok}/{total} identical")
sys.exit(0 if ok == total else 1)
