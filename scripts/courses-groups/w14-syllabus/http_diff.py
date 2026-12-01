#!/usr/bin/env python3
"""Gate 1 for courses#update from the syllabus form (body plus the course
summary checkbox) with syllabus_versioning on. Twin courses; compares status,
JSON (ids normalized, keys sorted) and the Version rows' yaml. Usage: http_diff.py SLOT"""
import json, os, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '../..')); from served import rust_served  # noqa: E402
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, RC, setup
HERE = os.path.dirname(os.path.abspath(__file__))

def put(base, cid, pseudo, body):
    data = urllib.parse.urlencode(body).encode()
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(pseudo), "Content-Type": "application/x-www-form-urlencoded",
         "X-Requested-With": "XMLHttpRequest"}
    try:
        r = pagediff.opener.open(urllib.request.Request(f"{base}/courses/{cid}", data=data, headers=h, method="POST"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = rust_served(r.headers)
    return r.status, r.read().decode(), served

def versions(cid):
    code = f'''puts JSON.generate(Version.where(versionable_type: "Course", versionable_id: {cid}).order(:id).map {{ |v| [v.number, v.yaml] }})'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

def norm(text, ids):
    text = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?(Z| UTC|[+-]\d\d:\d\d)?", "<time>", text)
    text = re.sub(rf"(?<!\d){ids['course']}(?!\d)", "<course>", text)
    text = re.sub(r"[A-Za-z0-9]{40}", "<uuid>", text)
    text = re.sub(r"(?<![\d.])\d{4,}(?![\d.])", "<id>", text)
    return text

ok = total = 0
CASES = [(st, fr, fl, pub) for pub in ("-", "offer") for st, fr, fl in
         (("on", "", "0"), ("off", "", "1"), ("on", "fresh", "0"), ("on", "", "1"), ("on", "", None))]
for start, fresh, flip, pub in CASES:
    s = setup(f"{HERE}/setup.rb", start, fresh or "-", "-", pub)
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        ids = s[side]
        body = [("_method", "PUT"), ("course[syllabus_body]", "<p>new body</p>")]
        if flip is not None:
            body += [("course[syllabus_course_summary]", "0"), ("course[syllabus_course_summary]", flip)]
        st, txt, served = put(base, ids["course"], ids["teacher"], body)
        # JSON key order (Rails lists attributes the action touched first) is not compared
        res[side] = (st, norm(json.dumps(json.loads(txt), sort_keys=True), ids), [(n, norm(y, ids)) for n, y in versions(ids["course"])], served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3]
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{pub} start={start} {fresh} summary={flip} status={a[0]} versions={len(a[2])} served={'rust' if b[3] else 'fallback'}")
    if not good:
        import difflib
        if a[1] != b[1]:
            print("\n".join(list(difflib.unified_diff(a[1].split(","), b[1].split(","), lineterm="", n=0))[:20]))
        for (na, ya), (nb, yb) in zip(a[2], b[2]):
            if ya != yb:
                print(f"version {na}:")
                print("\n".join(list(difflib.unified_diff(ya.splitlines(), yb.splitlines(), lineterm="", n=1))[:40]))
        if len(a[2]) != len(b[2]):
            print("version counts", len(a[2]), len(b[2]))
print(f"{ok}/{total} identical")
sys.exit(ok != total)
