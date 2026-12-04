"""Gate 1: assignments#show for an LTI 1.3 external_tool assignment. Each server gets
its own course (same shape). Compared: status, the page (per-request randomness masked:
form/wrapper ids, the lti_message_hint JWT, CSRF), and the id_token claims each server
cached in Redis under the hint's verifier, with per-server ids replaced by names and
nonce/iat/exp masked (they differ between two Rails runs). Usage: RAILS RUST SETUP_JSON"""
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
def cached(html):
    m = re.search(r'name="lti_message_hint" id="lti_message_hint" value="([^"]+)"', html)
    if not m:
        return None, None
    p = m.group(1).split(".")[1]; p += "=" * (-len(p) % 4)
    hint = json.loads(base64.urlsafe_b64decode(p))
    raw = subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", DB, "GET",
                          f"{hint['context_type']}:external_tool:id_token:{hint['verifier']}"], capture_output=True, text=True).stdout.strip()
    for k in ("verifier", "exp"):
        hint[k] = "X"
    payload = json.loads(raw) if raw else None
    if payload:
        for k in ("nonce", "iat", "exp"):
            payload["post_payload"][k] = "X"
    return hint, payload
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'tool_(content|form)_\d+',
       r'data-tool-wrapper-id="[0-9a-f-]+"', r'"LTI_TOOL_FORM_ID":"\d+"', r'id="lti_message_hint" value="[^"]+"',
       r'"current_user_uuid":"[^"]*"', r'"current_user_usage_metrics_id":"[^"]*"', r'"user_cache_key":"[^"]*"',
       r'"anonymous_id":"[^"]*"', r'outcome_groups/\d+', r'"ROOT_OUTCOME_GROUP":\{"id":"\d+"', r'"SECTION_LIST":\[\{"id":"\d+"', r'"SUBMISSION_ID":"\d+"']
def norm(t, side):
    w = S[side]
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    t = names(t, side)
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
def names(t, side):
    w = S[side]
    for k in ("course", "a", "nt", "tool", "key", "tool2", "key2", "li", "li2", "t", "s", "o", "ut", "us", "uo"):
        t = re.sub(rf"(?<![\d.]){w[k]}(?!\d)", k.upper(), t) if w[k] and w[k] >= 100 else t
    # HMAC opaque ids and per-user uuids differ with the ids: compare their shape
    t = re.sub(r"\b[0-9a-f]{40}\b", "H40", t)
    t = re.sub(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "UUID", t)
    return t.replace(f"test tool {side}", "test tool SIDE")
cases = [(who, k) for who in ("t", "s") for k in ("a", "nt")] + [("o", "a"), (None, "a")]
same = 0
for who, k in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        st, loc, body, hd = get(base, f"/courses/{w['course']}/assignments/{w[k]}", w[who] if who else None)
        hint, payload = cached(body)
        pj = names(json.dumps(payload), side) if payload else None
        if side == "rust":
            served = "rust" if rust_served(hd) else "proxy"
        res.append((st, names(loc or "", side), norm(body, side), names(json.dumps(hint, sort_keys=True), side), pj))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], f"[{served}]", who, k, "| ags/nrps claims:",
          sum(c in (res[0][4] or "") for c in ("lti-ags/claim/endpoint", "lti-nrps/claim/namesroleservice", '"lineitem"')))
    if not ok:
        for i, label in ((3, "hint"), (4, "payload")):
            if res[0][i] != res[1][i]:
                print(f"  {label} rails", res[0][i]); print(f"  {label} rust ", res[1][i])
        if res[0][2] != res[1][2]:
            sa, sb = re.split(r"(?<=>)", res[0][2]), re.split(r"(?<=>)", res[1][2])
            print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:200]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
