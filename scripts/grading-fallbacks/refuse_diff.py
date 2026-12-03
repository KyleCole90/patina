"""Gate 1: the grades page refusal HTML (render_unauthorized_action on the
grades tab): a student of another course, and a student asking for a
classmate's grades. Bodies compared with per-side ids, request ids,
and asset fingerprints normalized."""
import difflib, json, os, re, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
def send(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Domain-Root-Account": str(S["root_id"]),
         "X-Canvas-Test-Pseudonym": str(p)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode(), r.headers
def norm(t, w):
    for k, v in sorted(w.items(), key=lambda kv: -len(str(kv[1]))):
        if isinstance(v, int) and v > 99:
            t = re.sub(rf"(?<!\d){v}(?!\d)", k.upper(), t)
    t = t.replace(str(S["root_id"]), "ROOT")
    t = re.sub(r"GS (rails|rust)", "GS SIDE", t)
    t = re.sub(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", "UUID", t)
    t = re.sub(r'"(csrf_token|authenticity_token)"[^,}]*', r'"\1":X', t)
    t = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1X", t)
    t = re.sub(r"page_view_token=[^\"&]*", "page_view_token=X", t)
    # per-user values: each side's fixture is a different user
    t = re.sub(r'"(current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id)":"[^"]*"', r'"\1":"X"', t)
    t = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z", "NOW", t)
    # whitespace-only lines and indentation differ by template engine
    return "\n".join(l.strip() for l in t.splitlines() if l.strip())
def env(t):
    m = re.search(r"ENV = (\{.*?\});\n", t)
    return json.loads(m.group(1)) if m else None
cases = [("other course student", "x_p", "/courses/{course}/grades"), ("classmate's grades", "s1_p", "/courses/{course}/grades/{s2}")]
same = 0
for name, who, path in cases:
    out = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        st, b, h = send(base, path.format(**w), w[who])
        out.append((st, norm(b, w), side == "rust" and rust_served(h)))
    ok = out[0][:2] == out[1][:2]
    same += ok
    print("SAME" if ok else "DIFF", out[0][0], out[1][0], "rust" if out[1][2] else "proxy", name)
    if not ok:
        a, b = env(out[0][1]), env(out[1][1])
        if a and b:
            for k in sorted(set(a) | set(b)):
                if a.get(k) != b.get(k):
                    print("    ENV", k, json.dumps(a.get(k))[:150], "|", json.dumps(b.get(k))[:150])
        for l in list(difflib.unified_diff(out[0][1].splitlines(), out[1][1].splitlines(), lineterm="", n=0))[:30]:
            print("   ", l[:200])
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
