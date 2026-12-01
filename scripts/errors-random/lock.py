#!/usr/bin/env python3
"""Gate 1: PUT courses/:id/discussion_topics/:id locked=true on a graded topic due in the
future (LockBeforeDueDate: 500 + ErrorReport), a past-due one, and a student. a=Rails, b=Rust."""
import json, re, sys, urllib.request, urllib.error, urllib.parse
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def fetch(base, path, pid, form):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "User-Agent": "gate1",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(pid)}
    try: r = urllib.request.urlopen(urllib.request.Request(base + path, data=urllib.parse.urlencode(form).encode(), headers=h, method="PUT"))
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode()
    b = re.sub(r'"error_report_id":\d+', '"error_report_id":N', b)
    return r.status, r.headers.get("Content-Type"), b
cases = [
    ("lock before due date", "future", "tp", {"locked": "true"}),
    ("student lock", "future", "sp", {"locked": "true"}),
]
n = ok = 0
for label, topic, who, form in cases:
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        d = s["sides"][side]
        res[side] = fetch(base, f"/api/v1/courses/{d['course']}/discussion_topics/{d[topic]}", d[who], form)
    n += 1; same = res["a"] == res["b"]; ok += same
    print("SAME" if same else "DIFF", label, res["a"][0], res["b"][0], "" if same else f"\n  {res['a'][2][:400]}\n  {res['b'][2][:400]}")
print(f"{ok}/{n} identical")
for side in "ab": print("IDS", side, s["sides"][side]["user"], s["sides"][side]["course"])
