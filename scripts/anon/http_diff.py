#!/usr/bin/env python3
"""Gate 1 for logged-out access to public courses: sends each page request
with no session to Rails and to Rust and diffs status, Location, headers,
ENV and the normalized DOM of the page's main regions.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON [AREA...]"""
import difflib, html.parser, json, re, sys, urllib.error, urllib.request

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
areas = set(sys.argv[4:])
NOW = "2026-11-25T12:00:00Z"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
TOKEN_RE = re.compile(r"^[A-Za-z0-9+/=_-]{40,}$")
HEADERS = ["content-type", "cache-control", "pragma", "x-frame-options", "x-canvas-user-id", "location"]
REGIONS = ("content", "breadcrumbs", "left-side", "header", "flash_message_holder")


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


opener = urllib.request.build_opener(NoRedirect())


def fetch(base, path, accept):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1"}
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")


def env_diff(a, b, path="ENV"):
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only rails = {json.dumps(a[k])[:160]}")
            elif k not in a:
                out.append(f"{path}.{k}: only rust = {json.dumps(b[k])[:160]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
        if not out and list(a) != list(b):
            out.append(f"{path}: key order differs")
        return out
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        return [d for i in range(len(a)) for d in env_diff(a[i], b[i], f"{path}[{i}]")]
    return [] if a == b else [f"{path}: rails={json.dumps(a)[:160]} rust={json.dumps(b)[:160]}"]


class Dom(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.lines, self.depth, self.cap, self.title, self.in_title, self.body = [], 0, None, "", False, ""

    def handle_starttag(self, tag, attrs):
        m = dict(attrs)
        self.in_title |= tag == "title"
        if tag == "body":
            self.body = " ".join(m.get("class", "").split())
        if self.cap is None and m.get("id") in REGIONS:
            self.cap = self.depth
        if self.cap is not None:
            parts = []
            for k, v in sorted(attrs):
                v = " ".join((v or "").split())
                if k == "value" and m.get("name") == "authenticity_token" or TOKEN_RE.match(v):
                    v = "<token>"
                parts.append(f'{k}="{v}"')
            self.lines.append("  " * (self.depth - self.cap) + f"<{tag} {' '.join(parts)}>")
        if tag not in self.VOID:
            self.depth += 1

    def handle_endtag(self, tag):
        self.in_title &= tag != "title"
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
            if self.cap is not None and self.depth == self.cap:
                self.cap = None

    def handle_data(self, data):
        if self.in_title:
            self.title += data
        t = " ".join(data.split())
        if self.cap is not None and t:
            self.lines.append("  " * (self.depth - self.cap) + t)


def dom(text):
    d = Dom()
    d.feed(text)
    return " ".join(d.title.split()), d.body, d.lines


def compare(path, accept):
    a, b = fetch(rails, path, accept), fetch(rust, path, accept)
    probs = [f"status rails={a[0]} rust={b[0]}"] if a[0] != b[0] else []
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    if "json" in accept or "json" in a[1].get("content-type", ""):
        if a[2] != b[2]:
            probs.append(f"body rails={a[2][:300]!r} rust={b[2][:300]!r}")
        return a[0], probs
    ea, eb = ENV_RE.search(a[2]), ENV_RE.search(b[2])
    if bool(ea) != bool(eb):
        probs.append(f"ENV present rails={bool(ea)} rust={bool(eb)}")
    elif ea:
        probs += env_diff(json.loads(ea.group(1)), json.loads(eb.group(1)))[:25]
    (ta, ba, la), (tb, bb, lb) = dom(a[2]), dom(b[2])
    if ta != tb:
        probs.append(f"title rails={ta!r} rust={tb!r}")
    if ba != bb:
        probs.append(f"body class rails={ba!r} rust={bb!r}")
    if la != lb:
        probs.append("DOM:\n" + "\n".join(list(difflib.unified_diff(la, lb, "rails", "rust", lineterm=""))[:50]))
    if not ea and a[2] != b[2] and not la:
        probs.append(f"body rails={a[2][:300]!r} rust={b[2][:300]!r}")
    return a[0], probs


s = setup
HTML = "text/html,application/xhtml+xml"
cases = []
for c in ["pub", "priv"]:
    cid = s[c]
    cases += [
        ("modules", f"/courses/{cid}/modules"),
        ("assignments", f"/courses/{cid}/assignments"),
        ("assignments", f"/courses/{cid}/assignments/{s[c + '_assignment']}"),
        ("assignments", f"/courses/{cid}/assignments/syllabus"),
        ("files", f"/courses/{cid}/files"),
        ("quizzes", f"/courses/{cid}/quizzes"),
        ("quizzes", f"/courses/{cid}/quizzes/{s[c + '_quiz']}"),
        ("discussions", f"/courses/{cid}/discussion_topics"),
        ("discussions", f"/courses/{cid}/discussion_topics/{s[c + '_topic']}"),
        ("pages", f"/courses/{cid}/pages/{s[c + '_page']}"),
        ("search", f"/courses/{cid}/search"),
        ("k5", f"/courses/{cid}"),
    ]
cases += [("assignments", f"/courses/{s['syl']}/assignments/syllabus"), ("grades", "/grades")]

same = diff = 0
for area, path in cases:
    if areas and area not in areas:
        continue
    status, probs = compare(path, HTML)
    if probs:
        diff += 1
        print(f"DIFF {path} ({status}):\n  " + "\n  ".join(probs))
    else:
        same += 1
        print(f"same {path} ({status})")
print(f"{same} of {same + diff} identical")
sys.exit(1 if diff else 0)
