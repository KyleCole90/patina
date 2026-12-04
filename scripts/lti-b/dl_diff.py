"""Gate 1: resource_selection for an LTI 1.3 deep linking placement
(ActivityAssetProcessor, secure_params naming a new or an existing
assignment). Each server has its own course and registration. Compared:
status, Location, the page (per-request randomness masked: form and wrapper
ids, CSRF, the lti_message_hint JWT), the hint's claims, and the id_token
claims each server cached in Redis: per-server ids replaced by names, HMAC
ids and uuids by their shape, nonce/iat/exp masked (they differ between two
Rails runs), and the deep_link_return_url's data JWT decoded with its nonce
masked. Usage: RAILS RUST SETUP_JSON"""
import base64, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
DB = os.environ.get("REDIS_DB", "4")
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)
def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read().decode(), r.headers
def jwt_claims(tok):
    p = tok.split(".")[1]; p += "=" * (-len(p) % 4)
    return json.loads(base64.urlsafe_b64decode(p))
def cached(html):
    m = re.search(r'name="lti_message_hint" id="lti_message_hint" value="([^"]+)"', html)
    if not m:
        return None, None
    hint = jwt_claims(m.group(1))
    raw = subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", DB, "GET",
                          f"{hint['context_type']}:external_tool:id_token:{hint['verifier']}"], capture_output=True, text=True).stdout.strip()
    for k in ("verifier", "exp"):
        hint[k] = "X"
    payload = json.loads(raw) if raw else None
    if payload:
        pp = payload["post_payload"]
        for k in ("nonce", "iat", "exp"):
            pp[k] = "X"
        dl = pp.get("https://purl.imsglobal.org/spec/lti-dl/claim/deep_linking_settings")
        if dl:
            url, tok = dl["deep_link_return_url"].split("?data=")
            data = jwt_claims(tok)
            data["nonce"] = "X"
            dl["deep_link_return_url"] = [url, data]
    return hint, payload
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'tool_(content|form)_\d+',
       r'data-tool-wrapper-id="[0-9a-f-]+"', r'"LTI_TOOL_FORM_ID":"\d+"', r'id="lti_message_hint" value="[^"]+"',
       r'"current_user_uuid":"[^"]*"', r'"current_user_usage_metrics_id":"[^"]*"', r'"user_cache_key":"[^"]*"', r'"anonymous_id":"[^"]*"']
def names(t, side):
    w = S[side]
    t = t.replace(w["lc"], "LC")
    for k in sorted((k for k in w if isinstance(w[k], int)), key=lambda k: -len(str(w[k]))):
        t = re.sub(rf"(?<![\d.]){w[k]}(?!\d)", k.upper(), t) if w[k] >= 1000 else t
    t = re.sub(r"\b[0-9a-f]{40}\b", "H40", t)
    t = re.sub(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "UUID", t)
    return t
def norm(t, side):
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    t = names(t, side)
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
Q = "display=borderless&launch_type=ActivityAssetProcessor"
cases = [("teacher, new assignment", "t", f"{Q}&secure_params={{sp_new}}"),
         ("teacher, existing assignment", "t", f"{Q}&secure_params={{sp_existing}}"),
         ("teacher, no secure_params", "t", Q),
         ("student, new assignment", "s", f"{Q}&secure_params={{sp_new}}"),
         ("not enrolled", "o", f"{Q}&secure_params={{sp_new}}"),
         ("logged out", None, f"{Q}&secure_params={{sp_new}}")]
same = 0
for name, who, q in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        st, loc, body, hd = get(base, f"/courses/{w['course']}/external_tools/{w['tool']}/resource_selection?{q.format(**w)}", w[who] if who else None)
        hint, payload = cached(body)
        pj = names(json.dumps(payload, sort_keys=False), side) if payload else None
        if side == "rust":
            served = "rust" if rust_served(hd) else "proxy"
        res.append((st, names(loc or "", side), norm(body, side), names(json.dumps(hint, sort_keys=True), side), pj))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], f"[{served}]", name, "payload" if res[0][4] else "-",
          "| ags/nrps claims:", sum(c in (res[0][4] or "") for c in ("lti-ags/claim/endpoint", "lti-nrps/claim/namesroleservice")))
    if not ok:
        for i, label in ((1, "location"), (3, "hint"), (4, "payload")):
            if res[0][i] != res[1][i]:
                print(f"  {label} rails", res[0][i]); print(f"  {label} rust ", res[1][i])
        if res[0][2] != res[1][2]:
            sa, sb = re.split(r"(?<=>)", res[0][2]), re.split(r"(?<=>)", res[1][2])
            print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:120]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
