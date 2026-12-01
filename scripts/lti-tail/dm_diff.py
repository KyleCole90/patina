"""Gate 1: DELETE .../tool_proxies/:id/update (lti/tool_proxy#dismiss_update).
Compared: status, body (error_report_id masked), the proxy row (update_payload
cleared? updated_at moved?), and the ErrorReport row Rails writes (backtrace,
hostname, pid, request_id masked; Rust writes no Ruby frames).
Usage: RAILS RUST SETUP_JSON DB"""
import json, re, subprocess, sys, urllib.request, urllib.error
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def delete(base, path, p):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h, method="DELETE"), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.read().decode()
def report(rid, tpid, ctx):
    if not rid:
        return None
    row = sql(f"select concat_ws('|', message, category, email, user_agent, request_method, account_id is not null, user_id is not null, data) from error_reports where id = {rid}")
    row = re.sub(r"(hostname|pid|request_id|hash|REMOTE_ADDR): .*", r"\1: X", row)
    row = re.sub(rf"\b{ctx}\b", "CTX", row)
    row = re.sub(r"dm-[0-9a-f]{8}\.invalid", "dm-TAG.invalid", row)
    return re.sub(rf"(?<=/tool_proxies/){tpid}\b|(?<=tool_proxy_id: \"){tpid}\b", "TP", row)
cases = [("teacher, reachable ack", "ok", "t", "courses", S["course"]),
         ("teacher, unresolvable ack", "unres", "t", "courses", S["course"]),
         ("teacher, blocked ack host", "blocked", "t", "courses", S["course"]),
         ("teacher, payload without ack url", "nokey", "t", "courses", S["course"]),
         ("teacher, no pending update", "none", "t", "courses", S["course"]),
         ("student refused", "refused", "s", "courses", S["course"]),
         ("logged out", "anon", None, "courses", S["course"]),
         ("sub-account admin", "acct", "a", "accounts", S["sub"])]
same = 0
for name, k, who, kind, ctx in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        tp = S[side][k]
        before = sql(f"select updated_at from lti_tool_proxies where id = {tp}")
        st, ct, b = delete(base, f"/api/v1/{kind}/{ctx}/tool_proxies/{tp}/update", S[who] if who else None)
        rid = (re.search(r'"error_report_id":(\d+)', b) or [None, None])[1]
        row = sql(f"select concat_ws(',', workflow_state, update_payload is null, updated_at <> '{before}', product_version) from lti_tool_proxies where id = {tp}")
        res.append((st, ct, re.sub(r'"error_report_id":\d+', '"error_report_id":N', b), row, report(rid, tp, ctx)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][2][:100], res[0][3])
    if not ok:
        for side, r in zip(("rails", "rust "), res):
            print(f"  {side}", r)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
