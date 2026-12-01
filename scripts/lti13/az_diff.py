"""Gate 1: /api/lti/authorize. For each case, each server's user first launches its
assignment through Rails (which caches the id_token claims in Redis), then sends the
OIDC authorization request with that launch's form values. Compared: status, body
(error_report_id masked), whether the cached launch is gone, and the ErrorReport row
(request ids, hostname, pid, the Mime object hash and per-server ids masked).
Usage: RAILS RUST SETUP_JSON"""
import base64, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
RDB, DB = os.environ.get("REDIS_DB", "4"), os.environ.get("DB", "canvas_test_3")
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def redis(*a):
    return subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", RDB, *a], capture_output=True, text=True).stdout.strip()
def get(base, path, p, accept="text/html"):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def form(w, who):
    st, body = get(RAILS, f"/courses/{w['course']}/assignments/{w['a']}", w[who])
    vals = dict(re.findall(r'<input type="hidden" name="([a-z_]+)" id="[a-z_]+" value="([^"]*)"', body))
    p = vals["lti_message_hint"].split(".")[1]; p += "=" * (-len(p) % 4)
    hint = json.loads(base64.urlsafe_b64decode(p))
    return vals, f"{hint['context_type']}:external_tool:id_token:{hint['verifier']}"
def norm(t, w):
    t = re.sub(r'"error_report_id":\d+', '"error_report_id":N', t)
    t = re.sub(r"(hostname|pid|request_id|hash|REMOTE_ADDR|HTTP_USER_AGENT): .*", r"\1: X", t)
    t = re.sub(r"\b[0-9a-f]{40}\b", "H40", t)
    t = re.sub(r"eyJ[\w-]+\.[\w-]+\.[\w-]+", "JWT", t)
    for k in ("course", "a", "key", "ut", "us"):
        t = re.sub(rf"(?<!\d){w[k]}(?!\d)", k.upper(), t)
    return t
cases = [("teacher", "t", {}), ("student", "s", {}), ("wrong login_hint", "s", {"login_hint": "nope"}), ("bad scope", "t", {"scope": "x"})]
same = 0
for name, who, override in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        vals, key = form(w, who)
        q = {"client_id": vals["client_id"], "login_hint": vals["login_hint"], "lti_message_hint": vals["lti_message_hint"],
             "nonce": "jkl", "prompt": "none", "redirect_uri": "https://www.tool.com/launch", "response_mode": "form_post",
             "response_type": "id_token", "scope": "openid", "state": "asdf"}
        q.update(override)
        before = sql("select coalesce(max(id), 0) from error_reports")
        st, body = get(base, "/api/lti/authorize?" + urllib.parse.urlencode(q), w[who], "*/*")
        row = sql(f"select concat_ws('|', message, category, email, user_agent, request_method, account_id is not null, user_id is not null, data) from error_reports where id > {before} order by id limit 1")
        gone = redis("EXISTS", key) == "0"
        res.append((st, norm(body, w), gone, norm(row, w)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, "consumed" if res[0][2] else "kept")
    if not ok:
        for side, r in zip(("rails", "rust "), res):
            print(f"  {side}", r)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
