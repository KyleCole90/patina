"""Gate 1: developer_keys#index for an account with LTI 1.3 dynamic registration
keys (tool_configuration, lti_registration, lti_registration_workflow_state).
Keys list only for the domain root account, so both servers read the same
keys. Compared: status and the whole body.
Usage: RAILS RUST SETUP DB"""
import json, os, re, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
SHARD = 10000000000000
def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), r.headers
def norm(t, side):
    return t
cases = [("admin", "a", ""), ("admin inherited", "a", "?inherited=true"), ("non-admin", "o", ""), ("logged out", None, "")]
same = 0
for name, who, q in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        st, body, hd = get(base, f"/api/v1/accounts/{S['root']}/developer_keys{q}", S[who] if who else None)
        res.append((st, norm(body, side)))
        if side == "rust":
            served = "rust" if rust_served(hd) else "proxy"
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], f"[{served}]", name, sum(str(k) in res[0][1] for k in S["keys"]), "fixture keys listed")
    if not ok:
        try:
            a, b = json.loads(res[0][1]), json.loads(res[1][1])
            for i, (x, y) in enumerate(zip(a, b)):
                if x != y:
                    print("  rails", json.dumps(x)[:3000]); print("  rust ", json.dumps(y)[:3000])
        except Exception:
            print("  rails", res[0][1][:1500]); print("  rust ", res[1][1][:1500])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
