"""Gate 1: the Turnitin score in submissions#show's header (teacher, owner,
peer reviewer, a "never" assignment, another course's student, logged out).
Compared: status, location, which server answered, and the header's
plagiarism markup (the page otherwise is submissions#show's own gate)."""
import json, os, re, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "grading-callbacks"))
import dbchanges as d
from served import rust_served
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)
def send(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html"}
    if p:
        h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location", ""), r.read().decode(), r.headers
def score(b, w):
    m = re.search(r'<span class="turnitin_score_container">.*?</span>\s*</span>|<span class="turnitin_score_container">(?:(?!</a>).)*</a>\s*</span>', b, re.S)
    t = m.group(0) if m else "-"
    for k, v in sorted(w.items(), key=lambda kv: -len(str(kv[1]))):
        if isinstance(v, int) and v > 99:
            t = re.sub(rf"(?<!\d){v}(?!\d)", k.upper(), t)
    return re.sub(r"submission_\d+", "submission_SUB", t)
P = "/courses/{course}/assignments/{a}/submissions/{s1}"
cases = [("logged out", None, P), ("stranger", "x_p", P), ("teacher", "t_p", P), ("owner", "s1_p", P),
         ("peer reviewer", "s2_p", P), ("owner, never", "s1_p", P.replace("{a}", "{never}")), ("teacher, never", "t_p", P.replace("{a}", "{never}"))]
same = 0
for name, who, path in cases:
    out = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        x = d.mark()
        st, loc, b, h = send(base, path.format(**w), w[who] if who else None)
        ch = d.changes(x)
        for t in ("page_views", "asset_user_accesses", "sessions"):
            ch.pop(t, None)
        names = {v: k.upper() for k, v in w.items() if isinstance(v, int)}
        out.append((st, re.sub(r"\d+", "N", loc), score(b, w), d.normalize(ch, names, mask_cols=("uuid",)), side == "rust" and rust_served(h)))
    diffs = d.diff(out[0][3], out[1][3])
    ok = out[0][:3] == out[1][:3] and not diffs
    same += ok
    print("SAME" if ok else "DIFF", out[0][0], out[1][0], "rust" if out[1][4] else "proxy", name, "|", out[0][2][:160].replace("\n", " "))
    if out[0][:3] != out[1][:3]:
        print("   rails:", repr(out[0][2]))
        print("   rust: ", repr(out[1][2]))
    for l in diffs[:10]:
        print("   ", l)
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
