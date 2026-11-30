#!/usr/bin/env python3
"""Wave 13 gate 1: terms#update (POST _method=PUT) on a term with a course:
date changes touch courses and recompute enrollment states."""
import json, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
def req(form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json, text/javascript, */*", "X-Requested-With": "XMLHttpRequest",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "Content-Type": "application/x-www-form-urlencoded",
         "X-Canvas-Test-Pseudonym": str(S["admin"])}
    r = urllib.request.Request(f"{base}/accounts/{S['account_id']}/terms/{S['term']}", data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try: r = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode()
    try:
        b = json.loads(b); t = b.get("enrollment_term", {})
        for k in ("id", "root_account_id", "created_at", "updated_at", "filter_courses_by_term"): t.pop(k, None)
        for o in t.get("enrollment_dates_overrides", []):
            for k in ("id", "enrollment_term_id", "context_id", "root_account_id", "created_at", "updated_at"): o["enrollment_dates_override"].pop(k, None)
    except Exception: b = b[:200]
    return [r.status, b]
cases = [
    ("end in past", {"_method": "PUT", "enrollment_term[name]": "T1", "enrollment_term[start_at]": "2020-01-01", "enrollment_term[end_at]": "2020-02-01"}),
    ("unchanged repeat", {"_method": "PUT", "enrollment_term[name]": "T1", "enrollment_term[start_at]": "2020-01-01", "enrollment_term[end_at]": "2020-02-01"}),
    ("student override", {"_method": "PUT", "enrollment_term[name]": "T1", "enrollment_term[start_at]": "2020-01-01", "enrollment_term[end_at]": "2020-02-01",
                          "enrollment_term[overrides][student_enrollment][start_at]": "2020-01-01", "enrollment_term[overrides][student_enrollment][end_at]": "2099-01-01"}),
]
cases.append(("override repeat", cases[-1][1]))
print(json.dumps([[n, req(f)] for n, f in cases]))
