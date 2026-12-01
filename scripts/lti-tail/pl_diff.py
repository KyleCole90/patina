"""Gate 1: assignments#show for an external tool assignment in a module: one
with a config tool (`tool_settings_tool`) in a must_mark_done module (not
done, done, teacher), one in two modules. Each server has its own
course; per-server ids are replaced by names and per-request values masked.
Usage: RAILS RUST SETUP_JSON"""
import difflib, json, re, sys, urllib.error, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)
def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'"current_user_uuid":"[^"]*"',
       r'"current_user_usage_metrics_id":"[^"]*"', r'name="oauth_(nonce|timestamp|signature)" id="oauth_\w+" value="[^"]*"',
       r'tool_(content|form)_\d+', r'data-tool-wrapper-id="[0-9a-f-]+"', r'"LTI_TOOL_FORM_ID":"\d+"', r'value="[0-9a-f]{40}"', r'"lis_result_sourcedid" value="[^"]*"', r'"user_cache_key":"[^"]*"', r'"anonymous_id":"[^"]*"',
       r'outcome_groups/\d+', r'"ROOT_OUTCOME_GROUP":\{"id":"\d+"', r'"SECTION_LIST":\[\{"id":"\d+"', r'"SUBMISSION_ID":"\d+"']
def norm(t, side):
    w = S[side]
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    for n, v in w["lc"].items():
        t = t.replace(v, f"LC_{n.upper()}")
    for n in sorted((n for n in w if n != "lc"), key=lambda n: -len(str(w[n]))):
        t = re.sub(rf"(?<![\d.]){w[n]}(?!\d)", n.upper(), t) if w[n] >= 100 else t
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
same = 0
cases = (("s", "a"), ("s2", "a"), ("t", "a"), ("s", "a2"), ("t", "a2"))
for who, k in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        st, body = get(base, f"/courses/{w['course']}/assignments/{w[k]}", w[who])
        res.append((st, norm(body, side)))
    ok = res[0] == res[1]
    same += ok
    m = re.search(r'"ASSET_PROCESSOR_EULA_LAUNCH_URLS":(\[[^\]]*\])', res[0][1])
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], who, k, m.group(1) if m else "-")
    if not ok:
        sa, sb = re.split(r'(?<=>)|(?<=,)"', res[0][1]), re.split(r'(?<=>)|(?<=,)"', res[1][1])
        print("\n".join(x for x in list(difflib.unified_diff([x or "" for x in sa], [x or "" for x in sb], "rails", "rust", lineterm="", n=1))[:80]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
