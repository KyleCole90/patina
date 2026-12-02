"""Gate 1: LTI Advantage line items and results (GET
/api/lti/courses/:id/line_items[/:id[/results[/:id]]]) with Advantage access tokens. Each server has its own
registration, course and line items. Compared: status, content type,
Cache-Control, Link and the body, with per-server ids named. The bad-token
cases fall back (Rails writes an ErrorReport for them outside production)
and are compared too. Last, whether a request leaves the token's
`lti_advantage:<client id>-` throttle bucket in Redis on both servers.
Usage: RAILS RUST SETUP_JSON"""
import json, re, sys, urllib.error, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def get(base, path, tok):
    h = {"Host": "www.example.com", "Accept": "application/vnd.ims.lis.v2.lineitemcontainer+json"}
    if tok: h["Authorization"] = "Bearer " + tok
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Cache-Control"), r.headers.get("Link"), r.read().decode()
def names(t, side):
    w = S[side]
    t = t.replace(f"/results/{w['res']}", "/results/RES")
    for k in sorted((k for k in w if isinstance(w[k], int)), key=lambda k: -len(str(w[k]))):
        t = re.sub(rf"(?<![\d.]){w[k]}(?!\d)", k.upper(), t) if w[k] >= 100 else t
    return re.sub(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "UUID", t)
L = "/api/lti/courses/{course}/line_items"
cases = [("index", L, "tok"), ("index read-only scope", L + "?limit=1", "ro"), ("index page 2", L + "?limit=1&page=2", "tok"),
         ("index by tag", L + "?tag=t1", "tok"), ("index by resource_id", L + "?resource_id=r1&include[]=launch_url", "tok"),
         ("show", L + "/{li}", "tok"), ("show launch_url", L + "/{extra}?include[]=launch_url", "tok"),
         ("show other course", "/api/lti/courses/{course}/line_items/999999999", "tok"),
         ("show wrong resourceLinkId", L + "/{li}?resourceLinkId=nope", "tok"),
         ("results", L + "/{li}/results", "tok"), ("results page", L + "/{li}/results?limit=1&page=1", "tok"),
         ("result show", L + "/{li}/results/{res}", "tok"), ("result in other line item", L + "/{extra}/results/{res}", "tok"),
         ("results read-only lineitem scope", L + "/{li}/results", "ro"),
         ("no token", L, None), ("inactive binding key", L, "off"), ("missing course", "/api/lti/courses/999999999/line_items", "tok"),
         ("gibberish (fallback)", L, "gibberish"), ("expired (fallback)", L, "expired"), ("wrong aud (fallback)", L, "aud")]
same = 0
for name, path, tok in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        t = w.get(tok, tok) if tok else None
        r = get(base, path.format(**w), t)
        res.append(tuple(names(str(x), side) for x in r))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][4][:110])
    if not ok:
        print("  rails", res[0]); print("  rust ", res[1])
# `RequestThrottle`: a served request with a valid token is metered in the
# `lti_advantage:<client id>-<cluster>` bucket
import os, subprocess
def redis(*a):
    return subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", os.environ.get("REDIS_DB", "4"), *a],
                          capture_output=True, text=True).stdout.strip()
res = []
for base, side in ((RAILS, "rails"), (RUST, "rust")):
    w = S[side]
    key = f"request_throttling:lti_advantage:{w['dk']}-"
    redis("DEL", key)
    get(base, f"/api/lti/courses/{w['course']}/line_items/{w['li']}", w["tok"])
    fields = sorted(redis("HGETALL", key).split("\n")[0::2])
    res.append((fields, int(redis("TTL", key) or -2) > 0))
ok = res[0] == res[1]
same += ok
cases.append("bucket")
print("SAME" if ok else "DIFF", "throttle bucket", res)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
