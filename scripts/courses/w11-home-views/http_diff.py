#!/usr/bin/env python3
"""Gate 1 for courses#show home views, V2 student, observer, ?for_reload=1, trailing /."""
import difflib, html.parser, json, re, sys, urllib.error, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
d = json.load(open(sys.argv[3]))
HEADERS = ["content-type", "cache-control", "location", "x-frame-options"]
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

def fetch(base, path, pid):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if pid:
        h["X-Canvas-Test-Pseudonym"] = str(pid)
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
                v = re.sub(r"token=[^\"&]+", "token=<JWT>", v)
                v = re.sub(r"rev=[^\"&]+", "rev=<REV>", v)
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
    p = Dom(); p.feed(t); return p.lines

def env(t):
    m = ENV_RE.search(t)
    if not m:
        return None
    e = json.loads(m.group(1))
    # Normalize per-request nonces/timestamps inside JWTs if any
    return e

def env_diff(a, b, p="ENV"):
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b: out.append(f"{p}.{k}: only rails {json.dumps(a[k])[:160]}")
            elif k not in a: out.append(f"{p}.{k}: only rust {json.dumps(b[k])[:160]}")
            else: out += env_diff(a[k], b[k], f"{p}.{k}")
        return out
    if isinstance(a, str) and isinstance(b, str):
        na = re.sub(r"token=[^\"&]+", "token=<JWT>", a)
        nb = re.sub(r"token=[^\"&]+", "token=<JWT>", b)
        if na == nb:
            return []
    return [] if a == b else [f"{p}: rails={json.dumps(a)[:200]} rust={json.dumps(b)[:200]}"]

cases = [
    ("syl_teacher", f"/courses/{d['c_syl']}", d["teacher_p"]),
    ("syl_student", f"/courses/{d['c_syl']}", d["student_p"]),
    ("asg_teacher", f"/courses/{d['c_asg']}", d["teacher_p"]),
    ("asg_student", f"/courses/{d['c_asg']}", d["student_p"]),
    ("mod_v2_student", f"/courses/{d['c_mod']}", d["student_p"]),
    ("mod_v2_observer", f"/courses/{d['c_mod']}", d["observer_p"]),
    ("feed_for_reload", f"/courses/{d['c_feed']}?for_reload=1", d["teacher_p"]),
    ("feed_trailing_slash", f"/courses/{d['c_feed']}/", d["teacher_p"]),
    ("refused_outsider", f"/courses/{d['c_syl']}", d["outsider_p"]),
]

same = diff = 0
for name, path, pid in cases:
    a, b = fetch(rails_url, path, pid), fetch(rust_url, path, pid)
    probs = [f"status rails={a[0]} rust={b[0]}"] if a[0] != b[0] else []
    probs += [f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}" for h in HEADERS if a[1].get(h) != b[1].get(h)]
    if a[0] == 200 and b[0] == 200:
        probs += env_diff(env(a[2]), env(b[2]))
        da, db = dom(a[2]), dom(b[2])
        if da != db:
            probs.append("DOM differs:\n    " + "\n    ".join(list(difflib.unified_diff(da, db, "rails", "rust", n=1, lineterm=""))[:120]))
    if probs:
        diff += 1; print(f"DIFF {name} {path}\n  " + "\n  ".join(probs[:20]))
    else:
        same += 1; print(f"same {name} {path} status={a[0]}")
print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
