"""Gate 1 (lti-b): modules item_redirect for an external tool item: the
refusals (401 page, login redirect) and the 404 page in the course, plus the
launch pages. Compared: status, Location, the page with per-request values
masked, and the rows each request wrote. Usage: RAILS RUST SETUP_JSON DB"""
import json, os, re, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import dbchanges as d
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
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
    return r.status, r.headers.get("Location"), r.headers.get("Cache-Control"), r.read().decode(), r.headers
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'tool_(content|form)_\d+', r'"LTI_TOOL_FORM_ID":"\d+"',
       r'data-tool-wrapper-id="[0-9a-f-]+"', r'"current_user_uuid":"[^"]*"', r'"current_user_usage_metrics_id":"[^"]*"',
       r'"user_cache_key":"[^"]*"', r'name="oauth_(nonce|timestamp|signature)" (id="[^"]*" )?value="[^"]*"',
       r'"oauth_(nonce|timestamp|signature)":"[^"]*"', r'"anonymous_id":"[^"]*"', r'request_id[^<]{0,60}?[0-9a-f-]{36}']
KEYS = ("course", "other", "pub", "unpub", "oitem", "m", "tool", "t", "s", "o", "ut", "us", "uo")
def names(t, w):
    for k in KEYS:
        if w[k] >= 100:
            t = re.sub(rf"(?<![\d.]){w[k]}(?!\d)", k.upper(), t)
    t = re.sub(r"\b[0-9a-f]{40}\b", "H40", t)
    return re.sub(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b", "UUID", t)
def norm(t, w):
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    t = re.sub(r"\s+", " ", names(t, w)).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
cases = [("teacher pub", "t", "course", "pub"), ("student pub", "s", "course", "pub"), ("student unpub", "s", "course", "unpub"),
         ("teacher unpub", "t", "course", "unpub"), ("outsider", "o", "course", "pub"), ("logged out", None, "course", "pub"),
         ("other course's item", "t", "course", "oitem"), ("student other course's item", "s", "course", "oitem")]
same = 0
for name, who, c, item in cases:
    res, writes = [], []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        x = d.mark()
        st, loc, cc, body, hd = get(base, f"/courses/{w[c]}/modules/items/{w[item]}", w[who] if who else None)
        ch = d.changes(x)
        ints = {v: k.upper() for k, v in w.items() if isinstance(v, int)}
        writes.append(json.loads(names(json.dumps(d.normalize(ch, ints, mask_cols=("updated_at", "created_at", "last_access", "id", "uuid", "course_section_id"))), w)))
        res.append((st, names(loc or "", w), cc, norm(body, w)))
        if side == "rust":
            served = "rust" if rust_served(hd) else "proxy"
    diffs = d.diff(writes[0], writes[1])
    ok = res[0] == res[1] and not diffs
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], f"[{served}]", name, "| writes:", ",".join(sorted(writes[0])) or "-")
    if res[0] != res[1]:
        for i in range(3):
            if res[0][i] != res[1][i]:
                print("  rails", res[0][i]); print("  rust ", res[1][i])
        if res[0][3] != res[1][3]:
            a, b = res[0][3], res[1][3]
            i = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
            print("  rails ...", a[max(0, i - 200):i + 300]); print("  rust  ...", b[max(0, i - 200):i + 300])
    for line in diffs[:15]:
        print("   ", line)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
