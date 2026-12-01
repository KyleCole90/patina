#!/usr/bin/env python3
"""Gate 1 for courses#batch_update with sis_course_id: ids. Twin course sets;
compares status, JSON (ids normalized) and the queued job's event and course
list (each id mapped to its fixture position; the list's order is not
compared, since Rails plucks it without ORDER BY). Usage: http_diff.py SLOT"""
import json, os, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, RC, setup
HERE = os.path.dirname(os.path.abspath(__file__))

def put(base, path, pseudo, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(pseudo), "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, data=urllib.parse.urlencode(body).encode(), headers=h, method="PUT"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

def job(progress_id):
    code = f'''p = Progress.find({progress_id})
j = Delayed::Job.find_by(id: p.delayed_job_id)
puts JSON.generate(j && [j.handler, j.priority, j.queue, j.strand])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

def norm_handler(h, d):
    # the sis ids are resolved with `pluck(:id)` without ORDER BY (heap order),
    # so the course list's order is not compared: sort its lines
    h = re.sub(r"- - (\d+)\n((?:  - \d+\n)*)", lambda m: "- - " + "\n  - ".join(sorted([m.group(1)] + re.findall(r"\d+", m.group(2)))) + "\n", h)
    for n, i in enumerate(d["ids"]):
        h = re.sub(rf"(?<!\d){i}(?!\d)", f"<course{n}>", h)
    return re.sub(r"(?<![\d<])\d{3,}(?!\d)", "<id>", h)

ok = total = 0
s = setup(f"{HERE}/setup.rb")
CASES = [
    ("offer all sis", "admin", lambda d: [f"sis_course_id:{x}" for x in d["sis"][:3]], "offer"),
    ("undelete mixed", "admin", lambda d: [str(d["ids"][0]), f"sis_course_id:{d['sis'][3]}"], "undelete"),
    ("sis first then id", "admin", lambda d: [f"sis_course_id:{d['sis'][2]}", str(d["ids"][0]), f"sis_course_id:{d['sis'][2]}"], "conclude"),
    ("unknown sis", "admin", lambda d: ["sis_course_id:nope", f" sis_course_id:{d['sis'][1]} "], "delete"),
    ("teacher refused", "teacher", lambda d: [f"sis_course_id:{x}" for x in d["sis"][:3]], "offer"),
]
for name, who, ids_fn, ev in CASES:
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        d = s[side]
        body = [("event", ev)] + [("course_ids[]", x) for x in ids_fn(d)]
        st, txt, served = put(base, f"/api/v1/accounts/{s['account']}/courses", s[who], body)
        j = None
        try:
            js = json.loads(txt)
        except ValueError:
            js = txt
        if isinstance(js, dict) and "id" in js and st == 200:
            j = job(js["id"])
            if j:
                j[0] = norm_handler(j[0], d)
            js = {k: ("<v>" if k in ("id", "url", "created_at", "updated_at", "user_id") else v) for k, v in js.items()}
        res[side] = (st, js, j, served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3]
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{name} status={a[0]} job={a[2]}")
    if not good:
        print("  rails", a); print("  rust ", b)
print(f"{ok}/{total} identical")
sys.exit(ok != total)
