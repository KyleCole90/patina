"""Gate 1 diff: FIXTURES is {"cases": [[name, method, path, pseudonym_id, body_or_null], ...],
"mask": [regex, ...], "warm": bool,
"follow": bool (also request each rel="next" Link Rails sends)}. Each case goes 3 times to Rails and 3 times to Rust, on the
same DB state: Rails must agree with itself, and Rust with Rails (status, Location,
Link and the body with `mask` regexes replaced). Usage: RAILS RUST FIXTURES_JSON"""
import difflib, json, re, sys, urllib.error, urllib.request
RAILS, RUST, F = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+'] + F.get("mask", [])
def call(base, method, path, p, body):
    h = {"Host": "www.example.com", "Accept": F.get("accept", "application/json"), "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    data = None
    if body is not None:
        data = json.dumps(body).encode(); h["Content-Type"] = "application/json"
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    t = r.read().decode()
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    t = re.sub(r"\s+", " ", t).strip()
    if "html" in F.get("accept", ""):  # layout whitespace between tags
        t = re.sub(r">\s+<", "><", re.sub(r"\s+>", ">", t))
    return (r.status, r.headers.get("Location"), r.headers.get("Link"), t)
same = 0
cases = list(F["cases"])
i = 0
while i < len(cases):
    name, method, path, p, body = cases[i]
    i += 1
    if F.get("warm"):  # a first visit that writes (e.g. user preferences) goes to Rails once first
        call(RAILS, method, path, p, body)
    ra = [call(RAILS, method, path, p, body) for _ in range(3)]
    ru = [call(RUST, method, path, p, body) for _ in range(3)]
    stable = all(x == ra[0] for x in ra)
    ok = stable and all(x == ra[0] for x in ru)
    same += ok
    print("SAME" if ok else "DIFF", ra[0][0], ru[0][0], name, method, path, "" if stable else "(RAILS UNSTABLE)")
    nxt = re.search(r'<http://www\.example\.com([^>]*)>; rel="next"', ra[0][2] or "")
    if F.get("follow") and nxt and name.count(" next") < 4:
        cases.append([name + " next", method, nxt.group(1), p, body])
    if not ok:
        bad = next((x for x in ru if x != ra[0]), ru[0])
        if not stable:
            bad = next(x for x in ra if x != ra[0])
            print("  rails run vs rails run:")
        print("  rails:", ra[0][:3]); print("  rust: ", bad[:3])
        sa, sb = re.split(r"(?<=[>,])", ra[0][3]), re.split(r"(?<=[>,])", bad[3])
        print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:200]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
