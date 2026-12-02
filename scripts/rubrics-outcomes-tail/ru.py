#!/usr/bin/env python3
"""Gate 1: Batch 4 — rubrics_api upload/template/by_import_id, question_banks reorder, root assessment_questions, account_default write."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)

class NoRedir(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw):
        return None
opener = urllib.request.build_opener(NoRedir)

def fetch(base, method, path, pid, body=None, content_type="application/json", accept="application/json"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "User-Agent": "gate1"}
    data = None
    if body is not None:
        if isinstance(body, bytes):
            data = body
            h["Content-Type"] = content_type
        else:
            data = json.dumps(body).encode()
            h["Content-Type"] = "application/json"
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Content-Disposition"), r.read().decode("utf-8", "replace")

def multipart_csv(filename, csv_bytes):
    boundary = "----Gate1Boundary7MA4YWxkTrZu0gW"
    body = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="attachment"; filename="{filename}"\r\n'
        f"Content-Type: text/csv\r\n\r\n"
    ).encode() + csv_bytes + f"\r\n--{boundary}--\r\n".encode()
    return body, f"multipart/form-data; boundary={boundary}"

def norm(d, x):
    x = x if isinstance(x, str) else repr(x)
    if x.startswith("<!DOCTYPE"):
        m = re.search(r"<title>(.*?)</title>", x, re.S)
        x = "HTML " + (m.group(1).strip() if m else "?")
    elif x.startswith("{") or x.startswith("["):
        try:
            x = json.dumps(json.loads(x), sort_keys=True, separators=(",", ":"))
        except Exception:
            pass
    x = re.sub(r'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ', 'TIME', x)
    keys = sorted(((k, v) for k, v in d.items() if isinstance(v, int) and v >= 10), key=lambda kv: -len(str(kv[1])))
    for k, v in keys:
        x = re.sub(rf'(?<![0-9a-fA-F]){v}(?![0-9a-fA-F])', k.upper(), x)
    x = re.sub(r'"id":\d+', '"id":ID', x)
    x = re.sub(r'"attachment_id":\d+', '"attachment_id":AID', x)
    x = re.sub(r'rubric_upload_\d+\.csv', 'rubric_upload_ID.csv', x)
    x = re.sub(r'\b(teacher1|student1|admin)[ab]@example\.com', r'\1X@example.com', x)
    x = re.sub(r'"[ab], (teacher1|student1|admin)"', r'"X, \1"', x)
    x = re.sub(r'\b(teacher1|student1|admin|Course|Sub|ImpC|ImpA|CB|AB|GS|LG) [ab]\b', r'\1 X', x)
    x = re.sub(r'C[ab]\b', 'CX', x)
    return x

csv_sample = b"Rubric Name,Criteria Name,Criteria Description,Criteria Enable Range,Rating Name,Rating Description,Rating Points\nRNew,C1,D1,false,Full,Good,5\n"

cases = [
    # 1. upload_template
    ("upload_template logged out", "GET", "/api/v1/rubrics/upload_template", None, None, None),
    ("upload_template student ok", "GET", "/api/v1/rubrics/upload_template", "s1p", None, None),
    # 2. rubrics_by_import_id (course & account)
    ("course by_import logged out", "GET", "/api/v1/courses/{course}/rubrics/upload/{c_imp}/rubrics", None, None, None),
    ("course by_import student 403", "GET", "/api/v1/courses/{course}/rubrics/upload/{c_imp}/rubrics", "s1p", None, None),
    ("course by_import teacher ok", "GET", "/api/v1/courses/{course}/rubrics/upload/{c_imp}/rubrics", "t1p", None, None),
    ("acct by_import teacher 403", "GET", "/api/v1/accounts/{acct}/rubrics/upload/{a_imp}/rubrics", "t1p", None, None),
    ("acct by_import admin ok", "GET", "/api/v1/accounts/{acct}/rubrics/upload/{a_imp}/rubrics", "ap", None, None),
    # 3. upload (course & account) — no file 400 + multipart CSV ok
    ("course upload student 403", "POST", "/api/v1/courses/{course}/rubrics/upload", "s1p", None, None),
    ("course upload multipart ok", "POST", "/api/v1/courses/{course}/rubrics/upload", "t1p", lambda d: multipart_csv("r.csv", csv_sample), "multipart"),
    ("acct upload teacher 403", "POST", "/api/v1/accounts/{acct}/rubrics/upload", "t1p", None, None),
    ("acct upload multipart ok", "POST", "/api/v1/accounts/{acct}/rubrics/upload", "ap", lambda d: multipart_csv("r.csv", csv_sample), "multipart"),
    # 4. question_banks#reorder (course & account)
    ("course reorder logged out", "POST", "/courses/{course}/question_banks/{cb}/reorder", None, lambda d: {"order": f"{d['cq3']},{d['cq1']},{d['cq2']}"}, None),
    ("course reorder student 403", "POST", "/courses/{course}/question_banks/{cb}/reorder", "s1p", lambda d: {"order": f"{d['cq3']},{d['cq1']},{d['cq2']}"}, None),
    ("course reorder teacher ok", "POST", "/courses/{course}/question_banks/{cb}/reorder", "t1p", lambda d: {"order": f"{d['cq3']},{d['cq1']},{d['cq2']}"}, None),
    ("acct reorder teacher 403", "POST", "/accounts/{acct}/question_banks/{ab}/reorder", "t1p", lambda d: {"order": f"{d['aq2']},{d['aq1']}"}, None),
    ("acct reorder admin ok", "POST", "/accounts/{acct}/question_banks/{ab}/reorder", "ap", lambda d: {"order": f"{d['aq2']},{d['aq1']}"}, None),
    # 5. root /assessment_questions (no context -> 404)
    ("root aq post 404", "POST", "/assessment_questions", "t1p", lambda d: {}, None),
    ("root aq put 404", "PUT", "/assessment_questions/{cq1}", "t1p", lambda d: {}, None),
    ("root aq patch 404", "PATCH", "/assessment_questions/{cq1}", "t1p", lambda d: {}, None),
    ("root aq delete 404", "DELETE", "/assessment_questions/{cq1}", "t1p", None, None),
    # 6. PUT /accounts/:id/grading_schemes/account_default (write + recompute!)
    ("acct default teacher 403", "PUT", "/accounts/{acct}/grading_schemes/account_default", "t1p", lambda d: {"id": d["gs"]}, None),
    ("acct default admin set gs", "PUT", "/accounts/{acct}/grading_schemes/account_default", "ap", lambda d: {"id": d["gs"]}, None),
    ("acct default admin clear nil", "PUT", "/accounts/{acct}/grading_schemes/account_default", "ap", lambda d: {"id": None}, None),
]

n = ok = 0
for label, method, path, who, body_fn, kind in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = dict(s["sides"][side])
        p = path.format(**d)
        if kind == "multipart":
            body, ct = body_fn(d)
            raw = fetch(base, method, p, d[who] if who else None, body, content_type=ct)
        else:
            body = body_fn(d) if callable(body_fn) else body_fn
            raw = fetch(base, method, p, d[who] if who else None, body)
        res[side] = (raw[0],) + tuple(norm(d, x) if x else x for x in raw[1:])
    n += 1
    same = res["a"] == res["b"]
    ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0])
    if not same:
        for i in range(4):
            a, b = str(res["a"][i]), str(res["b"][i])
            if a != b:
                j = next((j for j in range(min(len(a), len(b))) if a[j] != b[j]), min(len(a), len(b)))
                print(f"  field {i} at {j}\n    rails: {a[max(0, j - 80):j + 260]!r}\n    rust:  {b[max(0, j - 80):j + 260]!r}")
print(f"{ok}/{n} identical")
for side in "ab":
    d = s["sides"][side]
    print("IDS", side, d["acct"], d["cb"], d["ab"], d["asg"], d["course"])
