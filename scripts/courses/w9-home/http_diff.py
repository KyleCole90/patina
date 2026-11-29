#!/usr/bin/env python3
"""Gate 1 for courses#show modules home HTML: status, headers, ENV and #content DOM.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import difflib, html.parser, json, re, sys, urllib.error, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
U = setup["users"]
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

BUNDLE_RE = re.compile(r'<script src="([^"]+)"|(?:js_bundles|deferred_bundles|bundles)[^\n]{0,400}')
def bundles(t):
    t = html.unescape(t)
    return [re.sub(r"-[0-9a-f]{6,}(?=[.\"])", "", m.group(0)) for m in BUNDLE_RE.finditer(t)]

def tokens(t):
    return t.count('name="authenticity_token"')

def env_diff(a, b, p="ENV"):
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b: out.append(f"{p}.{k}: only rails {json.dumps(a[k])[:150]}")
            elif k not in a: out.append(f"{p}.{k}: only rust {json.dumps(b[k])[:150]}")
            else: out += env_diff(a[k], b[k], f"{p}.{k}")
        return out
    return [] if a == b else [f"{p}: rails={json.dumps(a)[:200]} rust={json.dumps(b)[:200]}"]

c1, c2, c3 = setup["c1"], setup["c2"], setup["c3"]
CASES = [(w, f"/courses/{c1}") for w in ("teacher", "admin", "ta", "student", "observer", "outsider", None)]
CASES += [(w, f"/courses/{c}") for c in (setup["c4"], setup["c5"]) for w in ("teacher", "student", "admin")]
# modules index and course homes under another root, with and without its CSP
CASES += [(w, f"/courses/{setup['c4']}/modules") for w in ("teacher", "student")]
CASES += [(w, p) for p in (f"/courses/{setup['c6']}", f"/courses/{setup['c6']}/modules", f"/courses/{setup['c7']}") for w in ("teacher", "student")]
CASES += [("teacher", f"/courses/{c2}"), ("admin", f"/courses/{c2}"), ("teacher", f"/courses/{c3}"), ("student", f"/courses/{c3}")]
same = diff = 0
for who, path in CASES:
    a, b = fetch(rails_url, path, who), fetch(rust_url, path, who)
    probs = [f"status rails={a[0]} rust={b[0]}"] if a[0] != b[0] else []
    probs += [f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    if a[0] == 200:
        probs += env_diff(env(a[2]), env(b[2]))
        if bundles(a[2]) != bundles(b[2]):
            probs.append("bundles differ:\n    " + "\n    ".join(difflib.unified_diff(bundles(a[2]), bundles(b[2]), "rails", "rust", n=0, lineterm="")))
        if tokens(a[2]) != tokens(b[2]):
            probs.append(f"authenticity_token inputs rails={tokens(a[2])} rust={tokens(b[2])}")
        da, db = dom(a[2]), dom(b[2])
        if da != db:
            probs.append("DOM differs:\n    " + "\n    ".join(list(difflib.unified_diff(da, db, "rails", "rust", n=1, lineterm=""))[:400]))
    if probs:
        diff += 1; print(f"DIFF {path} who={who}\n  " + "\n  ".join(probs))
    else:
        same += 1; print(f"same {path} who={who} status={a[0]}")
print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
