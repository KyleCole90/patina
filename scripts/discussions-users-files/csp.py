#!/usr/bin/env python3
"""Gate 1: GET csp_settings for accounts and courses with external tools. One fixture, read-only;
each case runs 3 times on each side (tools are read without ORDER BY)."""
import json, sys, urllib.request, urllib.error
rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin)
def get(base, path):
    h = {"Host": "www.example.com", "Accept": "application/json", "Authorization": "Bearer " + s["tok"]}
    try: r = urllib.request.urlopen(urllib.request.Request(base + path.format(**s), headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return r.status, r.read().decode()
cases = [("sub account", "/api/v1/accounts/{sub}/csp_settings"), ("sub2 account", "/api/v1/accounts/{sub2}/csp_settings"),
         ("root account", "/api/v1/accounts/{root}/csp_settings"), ("course", "/api/v1/courses/{course}/csp_settings"),
         ("other course", "/api/v1/courses/{off}/csp_settings")]
ok = 0
for name, path in cases:
    a = [get(rails, path) for _ in range(3)]; b = [get(rust, path) for _ in range(3)]
    self_same = len(set(a)) == 1
    same = self_same and all(x == a[0] for x in b); ok += same
    print("SAME" if same else "DIFF", name, a[0][0], b[0][0], "" if self_same else "(rails differs from itself)")
    if not same or len(sys.argv) > 3: print("   R", a[0][1][:900]); print("   S", b[0][1][:900])
print(f"{ok}/{len(cases)} identical")
print("IDS a 0"); print("IDS b 0")
