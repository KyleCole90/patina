"""Gate 1 for /api/lti/authorize (lti-a). Each case launches the side's
assignment through Rails (caching the id_token claims in Redis), then sends
the OIDC request. Compared: status, body (CSRF tokens, request ids and
per-side ids masked), whether the cached launch was consumed, and the new
ErrorReport row. Usage: RAILS RUST SETUP_JSON"""
import base64, json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
RDB, DB = os.environ["REDIS_DB"], os.environ["DB"]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
def redis(*a):
    return subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", RDB, *a], capture_output=True, text=True).stdout.strip()
def get(base, path, p, accept="text/html"):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if p:
        h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), r.headers
def form(w, who):
    st, body, _ = get(RAILS, f"/courses/{w['course']}/assignments/{w['a']}", w[who])
    vals = dict(re.findall(r'<input type="hidden" name="([a-z_]+)" id="[a-z_]+" value="([^"]*)"', body))
    p = vals["lti_message_hint"].split(".")[1]; p += "=" * (-len(p) % 4)
    hint = json.loads(base64.urlsafe_b64decode(p))
    return vals, f"{hint['context_type']}:external_tool:id_token:{hint['verifier']}"
def norm(t, w):
    t = re.sub(r'"error_report_id":\d+', '"error_report_id":N', t)
    t = re.sub(r"(hostname|pid|request_id|hash|REMOTE_ADDR|HTTP_USER_AGENT): .*", r"\1: X", t)
    t = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="T"', t)
    t = re.sub(r'(nonce|csrf|_csrf_token|CSRF_TOKEN)([^\w]{1,6})[\w+/=%-]{20,}', r"\1\2X", t)
    t = re.sub(r"\b[0-9a-f]{40}\b", "H40", t)
    t = re.sub(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "UUID", t)
    t = re.sub(r"eyJ[\w-]+\.[\w-]+\.[\w-]+", "JWT", t)
    for k in ("course", "a", "key", "off", "ut", "us", "uo", "t", "s", "o"):
        t = re.sub(rf"(?<!\d){w[k]}(?!\d)", k.upper(), t)
    # HTML whitespace collapsed, as page-parity does
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
# name, launching user, requesting user (None: logged out), overrides, drop, send twice
cases = [
    ("teacher", "t", "t", {}, [], False),
    ("student", "s", "s", {}, [], False),
    ("wrong login_hint", "s", "s", {"login_hint": "nope"}, [], False),
    ("outsider with student's hint", "s", "o", {}, [], False),
    ("bad scope", "t", "t", {"scope": "x"}, [], False),
    ("missing nonce and prompt", "t", "t", {}, ["nonce", "prompt"], False),
    ("missing scope", "t", "t", {}, ["scope"], False),
    ("no state", "s", "s", {"login_hint": "nope"}, ["state"], False),
    ("unauthorized client", "t", "t", {"client_id": "OFF"}, [], False),
    ("consumed launch", "t", "t", {}, [], True),
    ("logged out", "s", None, {}, [], False),
    ("logged out retried", "s", None, {"retried": "true"}, [], False),
    ("bad redirect_uri", "s", "s", {"login_hint": "nope", "redirect_uri": "https://evil.com/x"}, [], False),
    ("redirect_uri with the registered query", "s", "s", {"login_hint": "nope", "redirect_uri": "https://www.tool.com/q?y=2&x=1"}, [], False),
    ("redirect_uri missing the registered query", "s", "s", {"login_hint": "nope", "redirect_uri": "https://www.tool.com/q?x=2"}, [], False),
    ("consumed launch, bad redirect_uri", "t", "t", {"redirect_uri": "https://evil.com/x"}, [], True),
    ("escaped state", "s", "s", {"login_hint": "nope", "state": "<b>\"&'"}, [], False),
]
same = 0
for name, launcher, who, override, drop, twice in cases:
    res, served = [], []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        vals, key = form(w, launcher)
        q = {"client_id": vals["client_id"], "login_hint": vals["login_hint"], "lti_message_hint": vals["lti_message_hint"],
             "nonce": "jkl", "prompt": "none", "redirect_uri": "https://www.tool.com/launch", "response_mode": "form_post",
             "response_type": "id_token", "scope": "openid", "state": "asdf"}
        q.update({k: (str(w["off"]) if v == "OFF" else v) for k, v in override.items()})
        for k in drop:
            q.pop(k)
        path = "/api/lti/authorize?" + urllib.parse.urlencode(q)
        user = w[who] if who else None
        if twice:
            get(base, path, user, "*/*")
        before = sql("select coalesce(max(id), 0) from error_reports")
        st, body, hdrs = get(base, path, user, "*/*")
        served.append("rust" if rust_served(hdrs) else "proxy") if base == RUST else None
        row = sql(f"select concat_ws('|', message, category, email, user_agent, request_method, account_id is not null, user_id is not null, data) from error_reports where id > {before} order by id limit 1")
        gone = redis("EXISTS", key) == "0"
        res.append((st, norm(body, w), gone, norm(row, w)))
        if os.environ.get("DUMP") == name:
            print(side, st, dict(hdrs).get("Content-Type"), body[:600], row[:600])
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], served[0], name, "consumed" if res[0][2] else "kept")
    if not ok:
        for side, r in zip(("rails", "rust "), res):
            open(f"/tmp/lti-a-az-{side.strip()}.html", "w").write(r[1])
            print(f"  {side}", r[0], r[2], r[3][:300])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
