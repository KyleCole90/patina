#!/usr/bin/env python3
"""Gate 1: PUT on a group's child topic (pin-only and not) to Rails (side a) and Rust (side b)."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def put(base, side, payload, who):
    g, t = s["sides"][side]["group"], s["sides"][side]["child"]
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json",
         "X-Canvas-Test-Now": s["now"], "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + s[who]}
    r = urllib.request.Request(f"{base}/api/v1/groups/{g}/discussion_topics/{t}", data=json.dumps(payload).encode(), headers=h, method="PUT")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    for k in ("group", "root", "child"):
        body = re.sub(rf"\b{s['sides'][side][k]}\b", "0", body)
    body = re.sub(r'"(created_at|updated_at|last_reply_at|posted_at)":"[^"]*"', r'"\1":"T"', body)
    body = re.sub(r'"group_category_id":\d+', '"group_category_id":0', body)  # twin setup ids
    return body
cases = [("teacher message", {"message": "x"}, "teacher"), ("student pin", {"pinned": "1"}, "student"),
         ("teacher pin", {"pinned": "1"}, "teacher"), ("teacher unpin", {"pinned": "0"}, "teacher")]
ok = 0
for name, p, who in cases:
    a, b = put(rails, "a", p, who), put(rust, "b", p, who)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same:
        try:
            ja, jb = json.loads(norm("a", a[1])), json.loads(norm("b", b[1]))
            for k in sorted(set(ja) | set(jb)):
                if ja.get(k) != jb.get(k): print("   ", k, str(ja.get(k))[:300], "|", str(jb.get(k))[:300])
        except Exception: print("  ", norm("a", a[1])[:600], "\n  ", norm("b", b[1])[:600])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["root"], s["sides"][side]["child"])
