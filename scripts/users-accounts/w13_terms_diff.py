#!/usr/bin/env python3
"""Wave 13 gate 1: POST /accounts/:id/terms/:id with _method=put/delete
(jQuery formSubmit / confirmDelete). Fresh setup per side; diffs status,
body and the term rows."""
import json, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))


def req(base, path, who, form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*",
         "X-Requested-With": "XMLHttpRequest", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Forgery": "0", "Content-Type": "application/x-www-form-urlencoded"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(who)
    r = urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try: r = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except Exception: pass
    return r.status, scrub(body)

IDS = {str(v): k for k, v in S.items()}

def scrub(v):
    if isinstance(v, dict): return {k: ("T" if k in ("updated_at", "created_at") else "ID" if k == "id" and "enrollment_type" in v else scrub(x)) for k, x in v.items()}
    if isinstance(v, int) and str(v) in IDS: return IDS[str(v)]
    if isinstance(v, str):
        import re
        return re.sub(r"\d+", lambda m: IDS.get(m.group(0), m.group(0)), v)
    if isinstance(v, list): return [scrub(x) for x in v]
    return v

def cases(S):
    a, t1, t2 = S["account_id"], S["t1"], S["t2"]
    upd = {"_method": "PUT", "enrollment_term[name]": "Renamed", "enrollment_term[sis_source_id]": "sis1",
           "enrollment_term[start_at]": "2012-01-01", "enrollment_term[end_at]": "2012-02-01",
           "enrollment_term[overrides][StudentEnrollment][start_at]": "2012-01-05",
           "enrollment_term[overrides][StudentEnrollment][end_at]": ""}
    return [
        ("student put", f"/accounts/{a}/terms/{t1}", S["student"], upd),
        ("admin put", f"/accounts/{a}/terms/{t1}", S["admin"], upd),
        ("admin put lowercase", f"/accounts/{a}/terms/{t2}", S["admin"], {"_method": "put", "enrollment_term[name]": "T2b"}),
        ("student delete", f"/accounts/{a}/terms/{t2}", S["student"], {"_method": "delete"}),
        ("admin delete", f"/accounts/{a}/terms/{t2}", S["admin"], {"_method": "delete"}),
    ]

print(json.dumps([(n, req(base, p, w, f)) for n, p, w, f in cases(S)]))
