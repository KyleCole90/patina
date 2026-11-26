#!/usr/bin/env python3
"""Gate 1 HTTP parity for item 4: course files HTML page + refused users."""
import json, re, sys, urllib.error, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U, c = S["users"], S["course"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


opener = urllib.request.build_opener(NoRedirect())


def fetch(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("location"), r.read().decode("utf-8", "replace")


def env_of(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    return json.loads(m.group(1)) if m else None


same = diff = 0
# Use separate users (t1 vs t2, s1 vs s2) so we can compare asset_user_accesses rows afterward
pairs = [
    ("teacher", "t1", "t2"),
    ("student", "s1", "s2"),
    ("refused_outsider", "outsider", "outsider"),
    ("refused_unauth", None, None),
]
for label, w1, w2 in pairs:
    a = fetch(rails, f"/courses/{c}/files", w1)
    b = fetch(rust, f"/courses/{c}/files", w2)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[1] != b[1]:
        probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
    if a[0] == 200 and b[0] == 200:
        ea, eb = env_of(a[2]), env_of(b[2])
        for k in ("COURSE_ID", "FILES_CONTEXTS"):
            if (ea or {}).get(k) != (eb or {}).get(k):
                probs.append(f"ENV[{k}] rails={(ea or {}).get(k)!r} rust={(eb or {}).get(k)!r}")
    if probs:
        diff += 1
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
    else:
        same += 1
        print(f"same {label} status={a[0]}")

print(f"{same}/{same + diff} HTTP responses identical")
sys.exit(1 if diff else 0)
