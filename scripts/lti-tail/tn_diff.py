"""Gate 1: POST/DELETE /api/v1/accounts/:id/external_tools/top_nav_favorites/:id.
Each server has its own sub-account. Compared, in order (each step depends
on the last): status, body with per-server ids named, and the account's
settings row afterwards. Usage: RAILS RUST SETUP_JSON DB"""
import json, re, subprocess, sys, urllib.error, urllib.request
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def call(base, method, path, p):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"", headers=h, method=method), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Cache-Control"), r.read().decode()
def names(t, side):
    for k, v in sorted(S[side].items(), key=lambda kv: -len(str(kv[1]))):
        t = re.sub(rf"(?<![\d.]){v}(?!\d)", k.upper(), t) if v >= 100 else t
    return t
steps = [("add top1", "POST", "top1", "a"), ("add top1 again", "POST", "top1", "a"), ("add plain (no placement)", "POST", "plain", "a"),
         ("add missing tool", "POST", 999999999, "a"), ("add by non-admin", "POST", "top2", "o"), ("add logged out", "POST", "top2", None),
         ("add top2", "POST", "top2", "a"), ("remove top1", "DELETE", "top1", "a"), ("remove absent id", "DELETE", 12345, "a"),
         ("remove by non-admin", "DELETE", "top2", "o"), ("remove logged out", "DELETE", "top2", None)]
same = 0
for name, method, tool, who in steps:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        tid = w[tool] if isinstance(tool, str) else tool
        st, cc, body = call(base, method, f"/api/v1/accounts/{w['sub']}/external_tools/top_nav_favorites/{tid}", w[who] if who else None)
        row = sql(f"select coalesce(settings, '') from accounts where id = {w['sub']}")
        res.append((st, cc, names(body, side), names(row, side)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][2][:100])
    if not ok:
        print("  rails", res[0]); print("  rust ", res[1])
print(f"{same} of {len(steps)} identical")
sys.exit(0 if same == len(steps) else 1)
