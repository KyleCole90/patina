#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for Target F: GroupShell, plugin tabs, group/user files,
collaborations HTML, conferences HTML, and files#show JSON."""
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


def norm_unordered_conf_env(e):
    """Normalize only the 4 conference ENV lists that Rails builds without ORDER BY
    (`@context.active_groups`, `@context.course_sections.active`,
    `group.participating_users_in_context`, `section.participants`)."""
    if not isinstance(e, dict):
        return e
    e = dict(e)
    for key in ("groups", "sections"):
        if isinstance(e.get(key), list):
            e[key] = sorted(e[key], key=lambda item: str(item.get("id", "")) if isinstance(item, dict) else str(item))
    for key in ("group_user_ids_map", "section_user_ids_map"):
        if isinstance(e.get(key), dict):
            e[key] = {k: sorted(v) if isinstance(v, list) else v for k, v in e[key].items()}
    return e


def check_page(label, path, who, expect_status):
    a = fetch(rails, path, who)
    b = fetch(rust, path, who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if a[0] == 200 and b[0] == 200:
        for h in HTML_HEADERS:
            if a[1].get(h) != b[1].get(h):
                probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        ea, eb = env_of(a[2]), env_of(b[2])
        if ea is None or eb is None:
            probs.append(f"ENV missing: rails={ea is not None} rust={eb is not None}")
        else:
            probs += env_diff(norm_unordered_conf_env(ea), norm_unordered_conf_env(eb))[:20]
        ta, bca, la = parse_page(a[2])
        tb, bcb, lb = parse_page(b[2])
        if ta != tb:
            probs.append(f"title: rails={ta!r} rust={tb!r}")
        if bca != bcb:
            probs.append(f"body.class: rails={bca!r} rust={bcb!r}")
        if la != lb:
            diff = list(difflib.unified_diff(la, lb, fromfile="rails", tofile="rust", lineterm=""))[:40]
            probs.append("DOM diff:\n" + "\n".join(diff))
    return probs


def check_redir(label, path, who, expect_status):
    a = fetch(rails, path, who)
    b = fetch(rust, path, who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if a[0] == b[0] == 302 and a[1].get("location") != b[1].get("location"):
        probs.append(f"location rails={a[1].get('location')!r} rust={b[1].get('location')!r}")
    return probs


def check_json(label, path, who, expect_status):
    a = fetch(rails, path, who, accept="application/json")
    b = fetch(rust, path, who, accept="application/json")
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if a[0] == b[0]:
        try:
            ja, jb = json.loads(a[2]), json.loads(b[2])
            if isinstance(ja, dict):
                ja.pop("error_report_id", None)
            if isinstance(jb, dict):
                jb.pop("error_report_id", None)
            probs += env_diff(ja, jb, "body")[:20]
        except ValueError:
            if a[2] != b[2]:
                probs.append(f"body rails={a[2][:200]!r} rust={b[2][:200]!r}")
    return probs


c, g1 = s["course"], s["grp1"]
cases = [
    # Course page with plugins enabled (verifies plugin tabs!)
    ("page", "course files with plugins teacher", f"/courses/{c}/files", "teacher", 200),
    ("page", "course files with plugins student", f"/courses/{c}/files", "student", 200),
    # Group files HTML
    ("page", "group files teacher", f"/groups/{g1}/files", "teacher", 200),
    ("page", "group files student", f"/groups/{g1}/files", "student", 200),
    ("page", "group files search", f"/groups/{g1}/files/search", "student", 200),
    ("page", "group files outsider refused", f"/groups/{g1}/files", "outsider", 401),
    # User /files HTML
    ("page", "user /files student", "/files", "student", 200),
    ("page", "user /files/ trailing slash", "/files/", "student", 200),
    ("page", "user /files/search", "/files/search", "student", 200),
    ("redir", "user /files anon refused", "/files", None, 302),
    # Collaborations HTML
    ("page", "course collaborations teacher", f"/courses/{c}/collaborations", "teacher", 200),
    ("page", "course collaborations trailing slash", f"/courses/{c}/collaborations/", "teacher", 200),
    ("page", "course collaborations student", f"/courses/{c}/collaborations", "student", 200),
    ("page", "course collaborations outsider refused", f"/courses/{c}/collaborations", "outsider", 401),
    ("page", "group collaborations teacher", f"/groups/{g1}/collaborations", "teacher", 200),
    ("page", "group collaborations student", f"/groups/{g1}/collaborations", "student", 200),
    ("page", "group collaborations outsider refused", f"/groups/{g1}/collaborations", "outsider", 401),
    # Conferences HTML + show + BBB API
    ("page", "course conferences teacher", f"/courses/{c}/conferences", "teacher", 200),
    ("page", "course conferences student", f"/courses/{c}/conferences", "student", 200),
    ("page", "course conferences outsider refused", f"/courses/{c}/conferences", "outsider", 401),
    ("redir", "course conference show redirect", f"/courses/{c}/conferences/{s['c_wimba']}", "teacher", 302),
    ("page", "group conferences teacher", f"/groups/{g1}/conferences", "teacher", 200),
    ("page", "group conferences student", f"/groups/{g1}/conferences", "student", 200),
    ("json", "course conferences API with BBB", f"/api/v1/courses/{c}/conferences", "teacher", 200),
    # files#show JSON
    ("json", "course file show json teacher", f"/courses/{c}/files/{s['c_file']}", "teacher", 200),
    ("json", "user file show json student", f"/users/{s['student']}/files/{s['u_file']}", "student", 200),
    ("json", "course file show json outsider refused", f"/courses/{c}/files/{s['c_file']}", "outsider", 403),
]

same = diffs = 0
for kind, label, path, who, expect in cases:
    if kind == "page":
        probs = check_page(label, path, who, expect)
    elif kind == "redir":
        probs = check_redir(label, path, who, expect)
    else:
        probs = check_json(label, path, who, expect)
    if probs:
        diffs += 1
        print(f"DIFF [{label}] {who} {path}:")
        for p in probs:
            print("  " + p.replace("\n", "\n  "))
    else:
        same += 1
        print(f"OK   [{label}]")

print(f"\nSUMMARY: {same} of {same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs else 0)
