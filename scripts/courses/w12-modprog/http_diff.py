#!/usr/bin/env python3
"""Gate 1: courses#show classic modules home for a student without
progressions: status, headers, ENV, DOM, then the progression rows left behind."""
import subprocess
import difflib, html.parser, json, re, sys, urllib.error, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
verify_cmd = sys.argv[4]
U = {}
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

def progressions(cid):
    out = subprocess.run(verify_cmd.split() + [str(cid)], capture_output=True, text=True).stdout
    return [json.loads(l) for l in out.splitlines() if l.startswith("{")][0]["rows"]

# courses#show reads progressions but never writes them, so one course serves
# both servers: Rails first, then Rust, with the progression rows compared
# after each.
same = diff = 0
c = setup["pairs"][0]
U.update(student=c["student"], teacher=c["teacher"], outsider=setup["outsider"])
before = progressions(c["id"])
cases = ["student", "teacher", "outsider", None]
pages = {who: fetch(rails_url, f"/courses/{c['id']}", who) for who in cases}
after_rails = progressions(c["id"])
for who in cases:
    a, b = pages[who], fetch(rust_url, f"/courses/{c['id']}", who)
    probs = [f"status rails={a[0]} rust={b[0]}"] if a[0] != b[0] else []
    probs += [f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    if a[0] == 200:
        probs += env_diff(env(a[2]), env(b[2]))
        da, db = dom(a[2]), dom(b[2])
        if da != db:
            probs.append("DOM differs:\n    " + "\n    ".join(list(difflib.unified_diff(da, db, "rails", "rust", n=1, lineterm=""))[:80]))
    if probs:
        diff += 1; print(f"DIFF who={who}\n  " + "\n  ".join(probs))
    else:
        same += 1; print(f"same who={who} status={a[0]}")
after_rust = progressions(c["id"])
for name, x in [("rails", after_rails), ("rust", after_rust)]:
    if x == before:
        same += 1; print(f"same progressions after {name}: {[(r['mod'], r['wf'], r['lock']) for r in x]}")
    else:
        diff += 1; print(f"DIFF progressions after {name}\n  before: {json.dumps(before)}\n  after: {json.dumps(x)}")
print(f"{same} same, {diff} differ, {same + diff} total")
