#!/usr/bin/env python3
"""Gate 1 for a reply past DiscussionEntry::MAX_DEPTH: status and body."""
import json, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)


def post(base, topic, entry):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(s["teacher"]), "X-Canvas-Test-Forgery": "0"}
    url = f"{base}/api/v1/courses/{s['course_id']}/discussion_topics/{topic}/entries/{entry}/replies"
    r = urllib.request.Request(url, data=json.dumps({"message": "ohai"}).encode(), headers=h, method="POST")
    try:
        resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, resp.headers.get("content-type"), resp.read().decode()


(ta, ea), (tb, eb) = s["leaves"]
a, b = post(rails, ta, ea), post(rust, tb, eb)
print("SAME" if a == b else "DIFF", a, b)
sys.exit(0 if a == b else 1)
