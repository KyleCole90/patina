"""Gate 1: PUT .../tool_proxies/:id/update. Compared: status, body (error_report_id masked),
the proxy row, and the ErrorReport row Rails writes (backtrace, hostname, pid,
request_id and the Mime object hash masked; Rust writes no Ruby frames).
Usage: RAILS RUST SETUP_JSON DB"""
import json, re, subprocess, sys, urllib.request, urllib.error
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def put(base, path, p):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=b"", headers=h, method="PUT"), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.read().decode()
def report(rid, tpid, ctx):
    if not rid:
        return None
    row = sql(f"select concat_ws('|', message, category, email, user_agent, request_method, account_id is not null, user_id is not null, data) from error_reports where id = {rid}")
    row = re.sub(r"(hostname|pid|request_id|hash|REMOTE_ADDR): .*", r"\1: X", row)
    row = re.sub(rf"\b{ctx}\b", "CTX", row)
    return re.sub(rf"(?<=/tool_proxies/){tpid}\b|(?<=tool_proxy_id: \"){tpid}\b", "TP", row)
cases = [("teacher, payload without a profile", "bad", "t", "courses", S["course"]),
         ("teacher, no pending update", "none", "t", "courses", S["course"]),
         ("student refused", "refused", "s", "courses", S["course"]),
         ("sub-account admin", "acct", "a", "accounts", S["sub"])]
same = 0
for name, k, who, kind, ctx in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        tp = S[side][k]
        st, ct, b = put(base, f"/api/v1/{kind}/{ctx}/tool_proxies/{tp}/update", S[who])
        rid = (re.search(r'"error_report_id":(\d+)', b) or [None, None])[1]
        row = sql(f"select concat_ws(',', workflow_state, update_payload is not null, product_version) from lti_tool_proxies where id = {tp}")
        res.append((st, ct, re.sub(r'"error_report_id":\d+', '"error_report_id":N', b), row, report(rid, tp, ctx)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][2][:120])
    if not ok:
        for side, r in zip(("rails", "rust "), res):
            print(f"  {side}", r)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
