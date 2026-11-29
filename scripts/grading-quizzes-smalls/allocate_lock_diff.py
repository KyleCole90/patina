"""Gate 1: peer_reviews#allocate lock messages, Rails vs Rust. Usage: RAILS RUST SETUP_JSON"""
import json, sys, urllib.request, urllib.error
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def req(base, path, who):
    h = {"Host": "www.example.com", "X-Canvas-Test-Pseudonym": str(s[who]), "X-Canvas-Test-Domain-Root-Account": str(s["root"]),
         "Accept": "application/json"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"", headers=h, method="POST"))
    except urllib.error.HTTPError as e:
        r = e
    body = r.read()
    try: body = json.loads(body)
    except Exception: pass
    return r.status, body
c = s["course"]
cases = [(who, a) for a in ("future", "past", "both") for who in ("s1", "s2", "s3")] + [("teacher", "future")]
same = 0
for who, a in cases:
    p = f"/api/v1/courses/{c}/assignments/{s[a]}/allocate"
    x = req(rails, p, who)
    y = req(rust, p, who)
    ok = x == y; same += ok
    print("SAME" if ok else "DIFF", x[0], y[0], who, a, json.dumps(x[1])[:160], "" if ok else "| " + json.dumps(y[1])[:160])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
