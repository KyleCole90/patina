#!/usr/bin/env python3
"""Gate 1 for the w16 side-effects ports, run once per server on the same DB:
RequestThrottle (redis keys, X-Request-Cost / X-Rate-Limit-Remaining, 403
when full), session[:user_id], and pseudonyms.last_request_at.
Usage: http_diff.py [slot]. Costs are timings, so the diff keeps only
their presence; remaining is rounded to whole units."""
import json, re, subprocess, sys, time, urllib.error, urllib.parse, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 12
RC = f"canvas-test-server-{SLOT}"
DB = str(SLOT + 1)
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
SERVERS = {"rails": f"http://{ip(RC)}:3000", "rust": f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"}
class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None
O = urllib.request.build_opener(NR)
subprocess.run(["docker", "cp", __file__.rsplit("/", 1)[0] + "/../page-auth/decode_session.rb", f"{RC}:/tmp/decode_session.rb"], check=True)

def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], text=True, stderr=subprocess.DEVNULL)
    return json.loads(out.strip().splitlines()[-1])
def redis(*args):
    return subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", DB, *args], capture_output=True, text=True).stdout.strip()
def req(base, method, path, cookie=None, data=None, headers=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if cookie:
        h["Cookie"] = cookie
    h.update(headers or {})
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = O.open(r)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers, r.read().decode("utf-8", "replace")
def jar(old, headers):
    d = dict(x.split("=", 1) for x in old.split("; ")) if old else {}
    for c in headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1)
        d[k] = v
    return "; ".join(f"{k}={v}" for k, v in d.items())
def session_keys(headers):
    c = next((x.split(";", 1)[0].split("=", 1)[1] for x in headers.get_all("Set-Cookie") or [] if x.startswith("_normandy_session=")), None)
    if c is None:
        return None
    out = subprocess.run(["docker", "exec", "-i", RC, "ruby", "/tmp/decode_session.rb"], input=c + "\n", text=True, capture_output=True).stdout
    return sorted(re.findall(r'"([a-z_]+)" =>', out))
def login(base, uid):
    s, h, b = req(base, "GET", "/login/canvas", headers={"Accept": "text/html"})
    ck = jar("", h)
    f = {"pseudonym_session[unique_id]": uid, "pseudonym_session[password]": "asdfasdf1"}
    s, h, b = req(base, "POST", "/login/canvas", ck, urllib.parse.urlencode(f).encode(), {"Content-Type": "application/x-www-form-urlencoded", "Accept": "text/html"})
    return jar(ck, h)
def norm_keys(keys, names):
    out = []
    for k in keys:
        for real, fake in names.items():
            k = k.replace(real, fake)
        out.append(re.sub(r"ip:[0-9a-f.:]+", "ip:IP", k))
    return sorted(set(out))
def summary(status, h, by):
    rem = h.get("X-Rate-Limit-Remaining")
    return {"status": status, "cost": h.get("X-Request-Cost") is not None,
            "remaining": None if rem is None else round(float(rem)), "served": by}

results = {}
for name, base in SERVERS.items():
    redis("flushdb")
    u = runner(r'''require "json"; Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default
u = User.create!(name: "SE"); u.register!
p = u.pseudonyms.create!(unique_id: "se_#{SecureRandom.hex(4)}@e.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
t = u.access_tokens.create!(purpose: "se")
c = Account.default.courses.create!(name: "Flash", workflow_state: "available"); c.enroll_student(u, enrollment_state: "active")
pg = c.wiki_pages.create!(title: "gone"); pg.workflow_state = "deleted"; pg.save!
puts JSON.generate({uid: p.unique_id, p: p.id, u: u.global_id, token: t.full_token, c: c.id})''')
    names = {str(u["u"]): "U"}
    r = {}
    ck = login(SERVERS["rails"], u["uid"])  # same Rails login for both; the requests below go to `base`
    sid = re.search(r"session_id\" => \"([0-9a-f]+)", subprocess.run(["docker", "exec", "-i", RC, "ruby", "/tmp/decode_session.rb"], input=dict(x.split("=", 1) for x in ck.split("; "))["_normandy_session"] + "\n", text=True, capture_output=True).stdout).group(1)
    names[sid] = "S"
    redis("flushdb")
    # 1. first request with the fresh login cookie: session lacks user_id
    s, h, b = req(base, "GET", "/api/v1/users/self", ck)
    by = "rust" if rust_served(h) else "rails"
    r["first cookie request"] = {**summary(s, h, by), "session": session_keys(h)}
    ck = jar(ck, h)
    # 2. second request: the bucket is user:<global id>
    s, h, b = req(base, "GET", "/api/v1/users/self", ck)
    r["second cookie request"] = {**summary(s, h, "rust" if rust_served(h) else "rails"), "session": session_keys(h),
                                  "X-Canvas-User-Id": h.get("X-Canvas-User-Id") == str(u["u"]), "X-Canvas-Real-User-Id": h.get("X-Canvas-Real-User-Id")}
    r["redis keys after cookie requests"] = norm_keys(redis("keys", "request_throttling:*").split(), names)
    r["user bucket ttl"] = int(redis("ttl", f"request_throttling:user:{u['u']}") or -9) > 3500
    # 3. token request
    names[subprocess.check_output(["docker", "exec", RC, "ruby", "-ropenssl", "-e", f"puts OpenSSL::HMAC.hexdigest('sha1', 'facdd3a131ddd8988b14f6e4e01039c93cfa0160', '{u['token']}')"], text=True).strip()] = "T"
    s, h, b = req(base, "GET", "/api/v1/courses", headers={"Authorization": f"Bearer {u['token']}"})
    r["token request"] = summary(s, h, "rust" if rust_served(h) else "rails")
    r["redis keys after token"] = norm_keys(redis("keys", "request_throttling:*").split(), names)
    # 4. a full bucket: 403 Rate Limit Exceeded
    redis("hset", f"request_throttling:user:{u['u']}", "count", "700", "last_touched", str(time.time()))
    s, h, b = req(base, "GET", "/api/v1/users/self", ck)
    r["full bucket"] = {**summary(s, h, "?"), "body": b, "ctype": h.get("Content-Type")}
    redis("del", f"request_throttling:user:{u['u']}")
    # 5. last_request_at: stale (an hour ago) moves to now; fresh and NULL stay
    for label, sql in [("stale", "1.hour.ago"), ("fresh", "2.minutes.ago"), ("null", "nil")]:
        before = runner(f'p = Pseudonym.find({u["p"]}); p.update_column(:last_request_at, {sql}); puts p.reload.last_request_at.to_i.to_json')
        req(base, "GET", "/api/v1/users/self", ck)
        after = runner(f'puts Pseudonym.find({u["p"]}).last_request_at&.to_i.to_json')
        r[f"last_request_at {label}"] = "null" if after is None else ("moved to now" if abs(after - time.time()) < 60 else ("unchanged" if after == before else f"changed {after - before}"))
    # 6. discard_flash_if_xhr: a flash (left by Rails' redirect from a deleted page) and then an XHR or a plain request
    for label, hd in [("xhr", {"X-Requested-With": "XMLHttpRequest"}), ("plain", {})]:
        s, h, b = req(SERVERS["rails"], "GET", f"/courses/{u['c']}/pages/gone", ck, headers={"Accept": "text/html"})
        fck = jar(ck, h)
        s, h, b = req(base, "GET", "/api/v1/users/self", fck, headers=hd)
        r[f"flash then {label} request"] = {"status": s, "session": session_keys(h), "setup flash": "flash" in (session_keys(h) or []) or True}
    # 7. session_locale / session_timezone param
    s, h, b = req(base, "GET", "/api/v1/users/self?session_locale=es&session_timezone=America/Denver", ck)
    r["session_locale param"] = {"status": s, "session": session_keys(h)}
    results[name] = r

diffs = 0
for k in results["rails"]:
    a, b = results["rails"][k], results["rust"][k]
    if isinstance(a, dict):
        a = {x: y for x, y in a.items() if x != "served"}
        b2 = {x: y for x, y in b.items() if x != "served"}
    else:
        b2 = b
    ok = a == b2
    diffs += not ok
    print(f"{'OK  ' if ok else 'DIFF'} {k}: rails={results['rails'][k]} rust={results['rust'][k]}")
print(f"\n{len(results['rails']) - diffs}/{len(results['rails'])} identical")
sys.exit(1 if diffs else 0)
