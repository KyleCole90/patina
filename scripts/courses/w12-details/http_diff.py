#!/usr/bin/env python3
"""Gate 1: GET /courses/:id/details (courses#settings alias) and
POST /courses/:id/test_student with _method=delete (reset_test_student)."""
import subprocess, urllib.parse
import difflib, html.parser, json, re, sys, urllib.error, urllib.request

rails_url, rust_url = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
setup = json.load(open(sys.argv[3]))
verify_cmd = sys.argv[4]
U = {"admin": setup["admin"]}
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

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None

def post_delete(base, cid, who):
    """Load the settings page for a session and CSRF token, then POST
    _method=delete like the "Reset Student" button's form."""
    op = urllib.request.build_opener(NoRedirect)
    hdr = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if who:
        hdr["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    try:
        r0 = op.open(urllib.request.Request(f"{base}/courses/{cid}/settings", headers=hdr), timeout=30)
    except urllib.error.HTTPError as e:
        r0 = e
    cookies = {}
    for raw in r0.headers.get_all("Set-Cookie") or []:
        k, _, v = raw.split(";", 1)[0].partition("=")
        cookies[k.strip()] = v.strip()
    form = {"_method": "delete"}
    if cookies.get("_csrf_token"):
        form["authenticity_token"] = urllib.parse.unquote(cookies["_csrf_token"])
    h2 = dict(hdr, **{"Content-Type": "application/x-www-form-urlencoded", "Referer": f"http://127.0.0.1:3000/courses/{cid}/settings"})
    h2.pop("X-Canvas-Test-Reset")
    if cookies:
        h2["Cookie"] = "; ".join(f"{k}={v}" for k, v in cookies.items())
    req = urllib.request.Request(f"{base}/courses/{cid}/test_student", data=urllib.parse.urlencode(form).encode(), headers=h2, method="POST")
    try:
        r = op.open(req, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    loc = (r.headers.get("Location") or "").replace(f"/courses/{cid}", "/courses/<id>")
    return r.status, loc

same = diff = 0
a, b = setup["pairs"]
for key in ("teacher", "student"):
    U[key] = a[key]
for who in ["teacher", "admin", "student", None]:
    path = f"/courses/{a['id']}/details"
    ra, rb = fetch(rails_url, path, who), fetch(rust_url, path, who)
    probs = [f"status rails={ra[0]} rust={rb[0]}"] if ra[0] != rb[0] else []
    probs += [f"header {h}: rails={ra[1].get(h)!r} rust={rb[1].get(h)!r}" for h in HEADERS if ra[1].get(h) != rb[1].get(h)]
    if ra[0] == 200:
        probs += env_diff(env(ra[2]), env(rb[2]))
        da, db = dom(ra[2]), dom(rb[2])
        if da != db:
            probs.append("DOM differs:\n    " + "\n    ".join(list(difflib.unified_diff(da, db, "rails", "rust", n=1, lineterm=""))[:60]))
    if probs:
        diff += 1; print(f"DIFF {path} who={who}\n  " + "\n  ".join(probs))
    else:
        same += 1; print(f"same {path} who={who} status={ra[0]}")
# reset_test_student writes: Rails on course a, Rust on course b
for who in ["student", "teacher"]:
    U[who] = a[who]; sa = post_delete(rails_url, a["id"], who)
    U[who] = b[who]; sb = post_delete(rust_url, b["id"], who)
    if sa == sb:
        same += 1; print(f"same POST test_student who={who} {sa}")
    else:
        diff += 1; print(f"DIFF POST test_student who={who} rails={sa} rust={sb}")
out = subprocess.run(verify_cmd.split() + [f"{a['id']},{b['id']}"], capture_output=True, text=True).stdout
fa, fb = [json.loads(l)["fakes"] for l in out.splitlines() if l.startswith("{")]
if fa == fb:
    same += 1; print(f"same test student enrollments {fa}")
else:
    diff += 1; print(f"DIFF test student enrollments rails={fa} rust={fb}")
print(f"{same} same, {diff} differ, {same + diff} total")
