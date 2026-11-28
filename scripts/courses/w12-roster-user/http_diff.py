#!/usr/bin/env python3
"""Gate 1: context#roster_user (GET /courses/:id/users/:id) for teacher, TA,
student, observer, self and outsider viewers, then the asset_user_accesses
rows each server logged."""
import subprocess
import difflib, html.parser, json, re, sys, urllib.error, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
U = {}
verify_cmd = sys.argv[4]
HEADERS = ["content-type", "cache-control", "location", "x-frame-options"]
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

def fetch(base, path, who):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    req = urllib.request.Request(base + path, headers=h)
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try:
        r = urllib.request.build_opener(NoRedirect).open(req, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")

class Dom(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}
    def __init__(self, targets=("content", "right-side", "breadcrumbs", "section-tabs")):
        super().__init__(convert_charrefs=True)
        self.targets, self.lines, self.depth, self.cap = set(targets), [], 0, None
    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        if self.cap is None and a.get("id") in self.targets:
            self.cap = self.depth
        if self.cap is not None:
            parts = []
            for k, v in sorted(attrs):
                v = " ".join((v or "").split())
                if k == "value" and a.get("name") == "authenticity_token":
                    v = "<csrf>"
                parts.append(f'{k}="{v}"')
            self.lines.append("  " * (self.depth - self.cap) + f"<{tag} {' '.join(parts)}>")
        if tag not in self.VOID:
            self.depth += 1
    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1
    def handle_endtag(self, tag):
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
            if self.cap is not None and self.depth == self.cap:
                self.cap = None
    def handle_data(self, data):
        t = " ".join(data.split())
        if self.cap is not None and t:
            self.lines.append("  " * (self.depth - self.cap) + t)

def dom(t):
    d = Dom(); d.feed(t); return d.lines

def env(t):
    m = ENV_RE.search(t)
    return json.loads(m.group(1)) if m else None

def env_diff(a, b, p="ENV"):
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b: out.append(f"{p}.{k}: only rails {json.dumps(a[k])[:150]}")
            elif k not in a: out.append(f"{p}.{k}: only rust {json.dumps(b[k])[:150]}")
            else: out += env_diff(a[k], b[k], f"{p}.{k}")
        return out
    return [] if a == b else [f"{p}: rails={json.dumps(a)[:200]} rust={json.dumps(b)[:200]}"]


# courses#show reads progressions but never writes them, so one course serves
# both servers: Rails first, then Rust, with the progression rows compared
# after each.
BUNDLE_RE = re.compile(r"\.push\('([a-z0-9_/-]+)'\)|/bundles/([a-z0-9_]+)-[0-9a-f]+\.css")

def bundles(t):
    """js_bundle pushes and css_bundle names, in page order"""
    import html as h
    return [a or f"css:{b}" for a, b in BUNDLE_RE.findall(h.unescape(t))]

def aua():
    out = subprocess.run(verify_cmd.split() + [str(setup["course"])], capture_output=True, text=True).stdout
    return [json.loads(l) for l in out.splitlines() if l.startswith("{")][0]["rows"]

same = diff = 0
U.update(setup["users"])
uid = lambda n: setup["users"][n]["id"]
cid = setup["course"]
cases = [("teacher", uid("s1")), ("teacher", uid("ta")), ("teacher", uid("teacher")), ("teacher", uid("observer")),
         ("ta", uid("s1")), ("ta", uid("teacher")), ("s2", uid("s1")), ("s1", uid("s1")), ("s2", uid("teacher")), ("s1", uid("s2")), ("teacher", uid("s2")),
         ("observer", uid("s1")), ("teacher", uid("s3")), ("teacher", setup["nobody"]["id"]),
         ("outsider", uid("s1")), (None, uid("s1"))]
for who, target in cases:
    path = f"/courses/{cid}/users/{target}"
    a = fetch(rails_url, path, who)
    after_rails = aua()
    b = fetch(rust_url, path, who)
    after_rust = aua()
    probs = [f"status rails={a[0]} rust={b[0]}"] if a[0] != b[0] else []
    probs += [f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    if a[0] == 200:
        probs += env_diff(env(a[2]), env(b[2]))
        if bundles(a[2]) != bundles(b[2]):
            probs.append(f"bundles rails={bundles(a[2])} rust={bundles(b[2])}")
        da, db = dom(a[2]), dom(b[2])
        if da != db:
            probs.append("DOM differs:\n    " + "\n    ".join(list(difflib.unified_diff(da, db, "rails", "rust", n=1, lineterm=""))[:80]))
    # each server's visit should log the same access the same way
    ra = {(r["user"], r["code"]): r for r in after_rails}
    rb = {(r["user"], r["code"]): r for r in after_rust}
    for k, r in rb.items():
        prev = ra.get(k)
        exp_views = (prev["views"] if prev else 0)
        if prev and r["views"] not in (exp_views, exp_views + 1) or (prev and {**r, "views": 0} != {**prev, "views": 0}):
            probs.append(f"asset access differs: rails={prev} rust={r}")
        elif not prev:
            probs.append(f"asset access only after rust: {r}")
    if a[0] == 200 and len(after_rails) == len(after_rust) and after_rails == after_rust and any(k[0] == U[who]["id"] for k in ra if who):
        pass
    if probs:
        diff += 1; print(f"DIFF {path} who={who}\n  " + "\n  ".join(probs))
    else:
        same += 1; print(f"same {path} who={who} status={a[0]}")
print(f"{same} same, {diff} differ, {same + diff} total")
