#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for Wave 11 Batch 2: groups#show, context#roster group,
group collaborations HTML, and group conferences HTML."""
import difflib
import html.parser
import json
import re
import sys
import urllib.error
import urllib.request

rails, rust, setup_path = sys.argv[1:4]
s = json.load(open(setup_path))
FROZEN_NOW = "2026-11-25T12:00:00Z"
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
CSRF_META_RE = re.compile(r"^[A-Za-z0-9+/=_-]{40,}$")
HTML_HEADERS = [
    "content-type", "cache-control", "pragma", "x-frame-options",
    "x-content-type-options", "referrer-policy", "x-canvas-user-id",
]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedirect())


def fetch(base, path, who=None, accept="text/html,application/xhtml+xml"):
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": FROZEN_NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    req = urllib.request.Request(base + path, headers=h)
    try:
        r = opener.open(req, timeout=20)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


def env_of(page):
    m = ENV_RE.search(page)
    return json.loads(m.group(1)) if m else None


def env_diff(a, b, path="ENV"):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:180]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:180]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            out.append(f"{path}: len rails={len(a)} rust={len(b)}")
        for i in range(min(len(a), len(b))):
            out += env_diff(a[i], b[i], f"{path}[{i}]")
    elif a != b:
        out.append(f"{path}: rails={json.dumps(a)[:180]} rust={json.dumps(b)[:180]}")
    return out


class DomNorm(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}

    def __init__(self, targets=("content", "breadcrumbs", "left-side", "right-side")):
        super().__init__(convert_charrefs=True)
        self.targets = set(targets)
        self.lines, self.depth, self.capture_depth = [], 0, None
        self.in_title, self.title = False, ""
        self.body_class = ""

    def handle_starttag(self, tag, attrs):
        attr_map = dict(attrs)
        if tag == "title":
            self.in_title = True
        if tag == "body":
            self.body_class = " ".join(attr_map.get("class", "").split())
        if self.capture_depth is None and attr_map.get("id") in self.targets:
            self.capture_depth = self.depth
        if self.capture_depth is not None:
            parts = []
            for k, v in sorted(attrs):
                v = " ".join((v or "").split())
                if tag == "input" and attr_map.get("name") == "authenticity_token" and k == "value":
                    v = "<csrf>"
                if tag == "meta" and k == "content" and CSRF_META_RE.match(v):
                    v = "<volatile>"
                parts.append(f'{k}="{v}"')
            rel = self.depth - self.capture_depth
            self.lines.append("  " * rel + f"<{tag} {' '.join(parts)}>".replace(" >", ">"))
        if tag not in self.VOID:
            self.depth += 1

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1

    def handle_endtag(self, tag):
        if tag == "title":
            self.in_title = False
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
            if self.capture_depth is not None and self.depth == self.capture_depth:
                self.capture_depth = None

    def handle_data(self, data):
        if self.in_title:
            self.title += data
        if self.capture_depth is not None:
            text = " ".join(data.split())
            if text:
                rel = self.depth - self.capture_depth
                self.lines.append("  " * rel + text)


def parse_page(text):
    p = DomNorm()
    p.feed(text)
    return " ".join(p.title.split()), p.body_class, p.lines


def check_page(label, path, who, expect_status):
    a = fetch(rails, path, who)
    b = fetch(rust, path, who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if a[0] == 302 and b[0] == 302:
        if a[1].get("location") != b[1].get("location"):
            probs.append(f"location: rails={a[1].get('location')!r} rust={b[1].get('location')!r}")
    if a[0] == 200 and b[0] == 200:
        for h in HTML_HEADERS:
            if a[1].get(h) != b[1].get(h):
                probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        ea, eb = env_of(a[2]), env_of(b[2])
        if ea is None or eb is None:
            probs.append(f"ENV missing: rails={ea is not None} rust={eb is not None}")
        else:
            probs += env_diff(ea, eb)
        ta, bca, da = parse_page(a[2])
        tb, bcb, db = parse_page(b[2])
        if ta != tb:
            probs.append(f"title: rails={ta!r} rust={tb!r}")
        if bca != bcb:
            probs.append(f"body class: rails={bca!r} rust={bcb!r}")
        if da != db:
            diff = list(difflib.unified_diff(da, db, fromfile="rails", tofile="rust", lineterm=""))
            probs.append("DOM diff:\n" + "\n".join(diff[:60]))
    if probs:
        print(f"FAIL {label} ({path} as {who or 'anon'}):")
        for p in probs[:15]:
            print("  ", p)
        return False
    print(f"PASS {label} ({path} as {who or 'anon'}) -> {b[0]}")
    return True


g1 = s["grp1"]
g2 = s["grp2"]

cases = [
    ("group show teacher (grp1)", f"/groups/{g1}", "teacher", 200),
    ("group show teacher (grp2)", f"/groups/{g2}", "teacher", 200),
    ("group show student member", f"/groups/{g1}", "student", 200),
    ("group show student non-member refused", f"/groups/{g2}", "student", 401),
    ("group show outsider refused", f"/groups/{g1}", "outsider", 401),
    ("group show anon refused", f"/groups/{g1}", None, 302),
    ("group roster teacher", f"/groups/{g1}/users", "teacher", 200),
    ("group roster student member", f"/groups/{g1}/users", "student", 200),
    ("group roster student non-member refused", f"/groups/{g2}/users", "student", 401),
    ("group roster outsider refused", f"/groups/{g1}/users", "outsider", 401),
    ("group collaborations teacher", f"/groups/{g1}/collaborations", "teacher", 200),
    ("group collaborations student member", f"/groups/{g1}/collaborations", "student", 200),
    ("group collaborations trailing slash", f"/groups/{g1}/collaborations/", "student", 200),
    ("group collaborations outsider refused", f"/groups/{g1}/collaborations", "outsider", 401),
    ("group conferences teacher", f"/groups/{g1}/conferences", "teacher", 200),
    ("group conferences student member", f"/groups/{g1}/conferences", "student", 200),
    ("group conferences outsider refused", f"/groups/{g1}/conferences", "outsider", 401),
]

ok = sum(1 for c in cases if check_page(*c))
print(f"\nResult: {ok}/{len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
