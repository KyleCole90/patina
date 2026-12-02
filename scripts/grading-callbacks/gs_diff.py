"""Gate 1: gradebooks#grade_summary when a score_statistics row has no
median: status, location, and the rows each request writes."""
import json, os, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import dbchanges as d
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)

def send(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Domain-Root-Account": str(S["root_id"])}
    if p:
        h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    r.read()
    return r.status, r.headers.get("Location", ""), r.headers

cases = [("logged out", None), ("other course student", "x_p"), ("student", "s1_p"), ("student again", "s1_p"), ("teacher", "t_p")]
same = 0
for name, who in cases:
    out = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        names = {v: k.upper() for k, v in w.items() if isinstance(v, int)}
        x = d.mark()
        st, loc, hdrs = send(base, f"/courses/{w['course']}/grades", w[who] if who else None)
        ch = d.changes(x)
        for t in ("page_views", "asset_user_accesses", "sessions", "pseudonyms"):
            ch.pop(t, None)
        loc = loc.replace(str(w["course"]), "COURSE")
        served = rust_served(hdrs) if side == "rust" else None
        out.append((st, loc, d.normalize(ch, names, mask_cols=("uuid", "lti_context_id")), served))
    diffs = d.diff(out[0][2], out[1][2])
    ok = out[0][:2] == out[1][:2] and not diffs
    same += ok
    print("SAME" if ok else "DIFF", out[0][:2], out[1][:2], "rust" if out[1][3] else "proxy", name, "| writes:", ",".join(sorted(out[0][2])) or "-")
    for l in diffs[:20]:
        print("   ", l)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
