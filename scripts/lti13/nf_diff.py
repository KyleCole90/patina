"""Gate 1: Rails' router 404 for POST .../files/:id/originality_report with a Bearer
token (an LTI 2 tool's JWT, any unknown token) and with a real access token (Rust
proxies it). Compared: status, the page (CSRF, request ids, ErrorReport ids masked) and
the ErrorReport rows each request writes. Usage: RAILS RUST DB TOKEN"""
import re, subprocess, sys, urllib.error, urllib.request
RAILS, RUST, DB, REAL = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def post(base, token):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Authorization": f"Bearer {token}",
         "Content-Type": "application/x-www-form-urlencoded"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + "/api/lti/assignments/11/files/22/originality_report",
                                   data=b"originality_report%5Boriginality_score%5D=0.4", headers=h, method="POST"), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def norm(t):
    for pat in (r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
                r'content="[A-Za-z0-9+/=]{40,}"', r'value="\d+" name="error\[id\]"|name="error\[id\]"[^>]*value="\d*"'):
        t = re.sub(pat, "VOL", t)
    return re.sub(r"\s+", " ", t).strip()
def reports(before):
    rows = sql(f"select concat_ws('|', message, category, request_method) from error_reports where id > {before} order by id")
    return rows
lti2 = "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ0b29sIn0.c2lnbmF0dXJl"
cases = [("lti2 jwt", lti2), ("unknown hex", "0123456789abcdef" * 4), ("real token", REAL)]
same = 0
for name, tok in cases:
    res = []
    for base in (RAILS, RUST):
        before = sql("select coalesce(max(id), 0) from error_reports")
        st, body = post(base, tok)
        res.append((st, norm(body), reports(before)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][2][:120])
    if not ok:
        import difflib
        print("\n".join(list(difflib.unified_diff(re.split(r"(?<=>)", res[0][1]), re.split(r"(?<=>)", res[1][1]), "rails", "rust", lineterm="", n=1))[:40]))
        print("  reports", res[0][2], "|", res[1][2])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
