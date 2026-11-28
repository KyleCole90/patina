#!/usr/bin/env python3
"""Gate 1 for an unauthenticated GraphQL POST without a JSON Accept header:
status, Location, Cache-Control, body and which cookies are set. Args: rails rust doc"""
import json, sys, urllib.request

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None

def post(base, doc, accept):
    body = json.dumps({"operationName": "SpeedGraderLegacy_CommentBankItemsCount", "query": doc, "variables": {"userId": "1"}}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "Referer": "http://www.example.com/courses/1/gradebook/speed_grader?assignment_id=2"}
    if accept:
        h["Accept"] = accept
    req = urllib.request.Request(f"{base}/api/graphql", data=body, method="POST", headers=h)
    try:
        r = urllib.request.build_opener(NoRedirect).open(req)
        st, hd, b = r.status, r.headers, r.read()
    except urllib.error.HTTPError as e:
        st, hd, b = e.code, e.headers, e.read()
    cookies = sorted(c.split("=")[0] for c in hd.get_all("Set-Cookie") or [])
    return (st, hd.get("Location"), hd.get("Cache-Control"), b, cookies)

rails, rust, doc = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), open(sys.argv[3]).read()
bad = 0
for acc in ["*/*", "text/html", None]:
    a, b = post(rails, doc, acc), post(rust, doc, acc)
    print(("OK  " if a == b else "DIFF"), acc, a, "" if a == b else b)
    bad += a != b
print(f"SUMMARY: {3 - bad}/3 identical")
sys.exit(1 if bad else 0)
