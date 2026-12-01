#!/usr/bin/env python3
"""GET .../insights with real 64-hex SHA-256 stored hashes (matched, stale, attachment, all-done)."""
import json, sys, urllib.error, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))


def get(base, side, which):
    h = {
        "Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(s[f"teacher_{side}_p"]),
    }
    url = f"{base}/api/v1/courses/{s['course_' + side]}/discussion_topics/{s[which + '_' + side]}/insights"
    try:
        r = urllib.request.urlopen(urllib.request.Request(url, headers=h), timeout=60)
        st, body = r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        st, body = e.code, e.read().decode()
    for i in (1, 2, 3):
        body = body.replace(f'"{s[f"s{i}_{side}"]}"', f'"<s{i}>"')
    return st, body


ok, n = 0, 0
for which in ("topic", "done"):
    a, b = get(rails, "a", which), get(rust, "b", which)
    n += 1
    if a == b:
        ok += 1
        print(f"PASS {which}: {a}")
    else:
        print(f"FAIL {which}:\n  rails={a}\n  rust ={b}")
print(f"\nResult: {ok}/{n} identical")
sys.exit(0 if ok == n else 1)
