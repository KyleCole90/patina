"""Gate 1: assignments#show for LTI 1.1 external_tool assignments (content_tag_redirect).
Both servers get the same rows; per-request randomness is masked: oauth nonce, timestamp
and signature, the tool form id and the wrapper uuid. Usage: RAILS RUST FIXTURES_JSON"""
import difflib, json, re, sys, urllib.error, urllib.request
RAILS, RUST, F = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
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
    return r.status, r.headers.get("Location"), r.read().decode()
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'"current_user_roles":\[[^\]]*\]',
       r'name="oauth_(nonce|timestamp|signature)" id="oauth_\w+" value="[^"]*"', r'tool_(content|form)_\d+',
       r'data-tool-wrapper-id="[0-9a-f-]+"', r'"LTI_TOOL_FORM_ID":"\d+"']
def norm(t):
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
cases = [(w, a, p) for w, p in (("teacher", F["t"]), ("student", F["s"])) for a in ("a", "b", "c")]
cases += [("student", "e", F["s"]), ("teacher", "e", F["t"]), ("teacher", "d", F["t"]), ("student", "d", F["s"]), ("outsider", "a", F["o"]), ("anonymous", "a", None)]
same = 0
for who, k, p in cases:
    path = f"/courses/{F['course']}/assignments/{F[k]}"
    a, b = get(RAILS, path, p), get(RUST, path, p)
    na, nb = norm(a[2]), norm(b[2])
    ok = a[0] == b[0] and a[1] == b[1] and na == nb
    same += ok
    print("SAME" if ok else "DIFF", a[0], b[0], who, k)
    if not ok:
        sa, sb = re.split(r"(?<=>)", na), re.split(r"(?<=>)", nb)
        print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:400]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
