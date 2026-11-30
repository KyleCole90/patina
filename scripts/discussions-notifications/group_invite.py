#!/usr/bin/env python3
"""Gate 1 for POST /api/v1/groups/:id/invite."""
import json, re, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def req(base, side, group, who, invitees):
    d = s["sides"][side]
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Now": s["now"],
         "X-Canvas-Test-Time-Frozen": "1", "Authorization": "Bearer " + d[who], "Content-Type": "application/json"}
    body = json.dumps({"invitees": [i.format(**d) for i in invitees]}).encode()
    r = urllib.request.Request(f"{base}/api/v1/groups/{d[group]}/invite", data=body, headers=h, method="POST")
    try: resp = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: resp = e
    return resp.status, resp.read().decode()
def norm(side, body):
    d = s["sides"][side]
    for k in ("community", "agroup"):
        body = re.sub(rf"(?<!\d){d[k]}(?!\d)", k.upper(), body)
    body = re.sub(r'"(id|user_id)":\d+', r'"\1":0', body)
    body = re.sub(rf'(leonard|sheldon){side}@', r'\1@', body)
    return body
cases = [("member refused", "community", "btok", ["x{acct}@example.com"]),
         ("moderator invites new emails", "community", "mtok", ["leonard{s}@example.com", "sheldon{s}@example.com"]),
         ("existing login in another account", "agroup", "atok", ["{target}"]),
         ("existing member again", "community", "mtok", ["leonard{s}@example.com"])]
ok = 0
for name, g, who, inv in cases:
    a, b = req(rails, "a", g, who, inv), req(rust, "b", g, who, inv)
    same = a[0] == b[0] and norm("a", a[1]) == norm("b", b[1])
    ok += same
    print("SAME" if same else "DIFF", name, a[0], b[0])
    if not same: print("  ", norm("a", a[1])[:600], "\n  ", norm("b", b[1])[:600])
print(f"{ok}/{len(cases)} identical")
for side in "ab": print("IDS", side, s["sides"][side]["community"], s["sides"][side]["agroup"])
