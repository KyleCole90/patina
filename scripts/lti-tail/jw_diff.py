"""Gate 1: GET /api/lti/courses/:id/jwt_token on the x6 fixture (run
`common.sh jw x6`). Compared: status, content
type, Cache-Control, whether an ETag is sent, and the JWT's claims (key order kept) with per-server ids named, HMAC
ids by shape and iat masked; the signature is checked with the tool's
shared secret on both sides. Usage: RAILS RUST SETUP_JSON"""
import base64, hashlib, hmac, json, re, sys, urllib.error, urllib.parse, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)
def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    hdr = (r.headers.get("Cache-Control"), r.headers.get("ETag") is not None)
    return r.status, (r.headers.get("Content-Type") or "").split(";")[0] + str(hdr), r.read().decode()
def b64(s):
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))
def claims(body):
    try:
        tok = json.loads(body)["jwt_token"]
    except Exception:
        return None, body[:200]
    h, p, sig = tok.split(".")
    good = hmac.compare_digest(base64.urlsafe_b64encode(hmac.new(b"s", f"{h}.{p}".encode(), hashlib.sha256).digest()).rstrip(b"=").decode(), sig)
    c = json.loads(b64(p))
    c["iat"] = "X"
    return good, json.dumps(json.loads(b64(h))) + json.dumps(c)
def names(t, side):
    w = S[side]
    for k in sorted(w, key=lambda k: -len(str(w[k]))):
        t = re.sub(rf"(?<![\d.]){w[k]}(?!\d)", k.upper(), t) if w[k] >= 100 else t
    t = re.sub(r"\b[0-9a-f]{40}\b", "H40", t)
    return t
U = urllib.parse.quote("http://x6.example.com/launch", safe="")
cases = [("teacher, url and tool_id", "t", f"tool_launch_url={U}&tool_id={{tool}}"),
         ("teacher, url only", "t", f"tool_launch_url={U}"),
         ("student", "s", f"tool_launch_url={U}&tool_id={{tool}}"),
         ("unknown url", "t", "tool_launch_url=http%3A%2F%2Fnowhere.example.com%2F"),
         ("outsider", "o", f"tool_launch_url={U}"),
         ("logged out", None, f"tool_launch_url={U}")]
same = 0
for name, who, q in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        st, ct, body = get(base, f"/api/lti/courses/{w['course']}/jwt_token?{q.format(**w)}", w[who] if who else None)
        good, c = claims(body)
        res.append((st, ct, good, names(c, side)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, "signed" if res[0][2] else "")
    if not ok:
        print("  rails", res[0]); print("  rust ", res[1])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
