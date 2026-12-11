"""Gate 1: GET /asset_processors/:id/launch (Lti::AssetProcessorLaunchController#launch_settings).
Compares status, Location, HTML page (masking per-request randomness), decoded
lti_message_hint claims, and cached Redis id_token payload.
Usage: ap_launch_diff.py RAILS RUST SETUP_JSON"""
import base64, difflib, json, os, re, subprocess, sys, urllib.error, urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from served import rust_served

RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
REDIS_DB = os.environ.get("REDIS_DB", "4")

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw):
        return None
opener = urllib.request.build_opener(NoRedirect)

def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if p:
        h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read().decode(), r.headers

def jwt_claims(tok):
    p = tok.split(".")[1]
    p += "=" * (-len(p) % 4)
    return json.loads(base64.urlsafe_b64decode(p))

def cached(html):
    m = re.search(r'name="lti_message_hint" id="lti_message_hint" value="([^"]+)"', html)
    if not m:
        return None, None
    hint = jwt_claims(m.group(1))
    raw = subprocess.run(
        ["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", REDIS_DB, "GET",
         f"{hint['context_type']}:external_tool:id_token:{hint['verifier']}"],
        capture_output=True, text=True,
    ).stdout.strip()
    for k in ("verifier", "exp"):
        hint[k] = "X"
    payload = json.loads(raw) if raw else None
    if payload and "post_payload" in payload:
        for k in ("nonce", "iat", "exp"):
            if k in payload["post_payload"]:
                payload["post_payload"][k] = "X"
    return hint, payload

VOL = [
    r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"',
    r'"REQUEST_ID":"[^"]*"', r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+',
    r'tool_(content|form)_\d+', r'data-tool-wrapper-id="[0-9a-f-]+"', r'"LTI_TOOL_FORM_ID":"\d+"',
    r'id="lti_message_hint" value="[^"]+"', r'"current_user_uuid":"[^"]*"',
    r'"current_user_usage_metrics_id":"[^"]*"', r'"user_cache_key":"[^"]*"', r'"anonymous_id":"[^"]*"',
    r'\b[0-9a-f]{40}\b', r'\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b',
]

def norm(t):
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))

cases = [
    ("ap launch settings teacher", "teacher_p", f"/asset_processors/{S['ap']}/launch"),
    ("ap launch settings student", "s1_p", f"/asset_processors/{S['ap']}/launch"),
    ("ap launch settings outsider", "outsider_p", f"/asset_processors/{S['ap']}/launch"),
    ("ap launch settings logged out", None, f"/asset_processors/{S['ap']}/launch"),
    ("ap launch settings missing", "teacher_p", "/asset_processors/999999/launch"),
]

same = 0
for name, who, path in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        st, loc, body, hd = get(base, path, S[who] if who else None)
        hint, payload = cached(body)
        if side == "rust":
            served = "rust" if rust_served(hd) else "proxy"
        res.append((st, loc or "", norm(body), json.dumps(hint, sort_keys=True), json.dumps(payload, sort_keys=True)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], f"[{served}]", name, "payload" if res[0][4] != "null" else "-")
    if not ok:
        for i, label in ((1, "location"), (3, "hint"), (4, "payload")):
            if res[0][i] != res[1][i]:
                print(f"  {label} rails:", res[0][i])
                print(f"  {label} rust :", res[1][i])
        if res[0][2] != res[1][2]:
            sa, sb = re.split(r"(?<=>)", res[0][2]), re.split(r"(?<=>)", res[1][2])
            print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:80]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
