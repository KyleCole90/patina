#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for ExternalUrl module items (url_show): page + progression/asset access rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON [MODE]
MODE: 'step2' (progressions + index V2), 'step3' (+ items/bulk/module_html), 'all' (default)
"""
import difflib
import html.parser
import json
import re
import sys
import urllib.error
import urllib.request

rails, rust, setup_path = sys.argv[1:4]
mode = sys.argv[4] if len(sys.argv) > 4 else "all"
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
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:200]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:200]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            out.append(f"{path}: len rails={len(a)} rust={len(b)}")
        for i in range(min(len(a), len(b))):
            out += env_diff(a[i], b[i], f"{path}[{i}]")
    elif a != b:
        out.append(f"{path}: rails={json.dumps(a)[:200]} rust={json.dumps(b)[:200]}")
    return out


class DomNorm(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}

    def __init__(self, targets=None):
        super().__init__(convert_charrefs=True)
        self.targets = set(targets) if targets else None
        self.lines, self.depth, self.capture_depth = [], 0, (0 if targets is None else None)
        self.in_title, self.title = False, ""
        self.body_class = ""

    def handle_starttag(self, tag, attrs):
        attr_map = dict(attrs)
        if tag == "title":
            self.in_title = True
        if tag == "body":
            self.body_class = " ".join(attr_map.get("class", "").split())
        if self.targets is not None and self.capture_depth is None and attr_map.get("id") in self.targets:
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
            if self.targets is not None and self.capture_depth is not None and self.depth == self.capture_depth:
                self.capture_depth = None

    def handle_data(self, data):
        if self.in_title:
            self.title += data
        if self.capture_depth is not None:
            text = " ".join(data.split())
            if text:
                rel = self.depth - self.capture_depth
                self.lines.append("  " * rel + text)


def parse_page(text, targets=("content", "breadcrumbs")):
    p = DomNorm(targets=targets)
    p.feed(text)
    return " ".join(p.title.split()), p.body_class, p.lines


def parse_fragment(text):
    p = DomNorm(targets=None)
    p.feed(text)
    return p.lines


def check_html_page(label, path, who, expect_status=200):
    a = fetch(rails, path, who)
    b = fetch(rust, path, who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if expect_status is not None and b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if a[0] == 200 and b[0] == 200:
        for h in HTML_HEADERS:
            if a[1].get(h) != b[1].get(h):
                probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        ea, eb = env_of(a[2]), env_of(b[2])
        if ea is None or eb is None:
            probs.append(f"ENV missing: rails={ea is not None} rust={eb is not None}")
        else:
            probs += env_diff(ea, eb)[:20]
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


def check_fragment(label, path, who, expect_status=200, is_json_bulk=False):
    accept = "application/json" if is_json_bulk else "text/html"
    a = fetch(rails, path, who, accept=accept)
    b = fetch(rust, path, who, accept=accept)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if expect_status is not None and b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if a[0] == 200 and b[0] == 200:
        if is_json_bulk:
            ja, jb = json.loads(a[2]), json.loads(b[2])
            if set(ja.keys()) != set(jb.keys()):
                probs.append(f"keys rails={sorted(ja.keys())} rust={sorted(jb.keys())}")
            for k in sorted(set(ja.keys()) & set(jb.keys())):
                if ja[k].get("pagination") != jb[k].get("pagination"):
                    probs.append(f"mod {k} pagination rails={ja[k].get('pagination')} rust={jb[k].get('pagination')}")
                la = parse_fragment(ja[k].get("html", ""))
                lb = parse_fragment(jb[k].get("html", ""))
                if la != lb:
                    diff = list(difflib.unified_diff(la, lb, fromfile=f"rails:{k}", tofile=f"rust:{k}", lineterm=""))[:30]
                    probs.append(f"mod {k} html diff:\n" + "\n".join(diff))
        else:
            if a[1].get("link") != b[1].get("link"):
                probs.append(f"link header: rails={a[1].get('link')!r} rust={b[1].get('link')!r}")
            la, lb = parse_fragment(a[2]), parse_fragment(b[2])
            if la != lb:
                diff = list(difflib.unified_diff(la, lb, fromfile="rails", tofile="rust", lineterm=""))[:40]
                probs.append("fragment DOM diff:\n" + "\n".join(diff))
    return probs


import subprocess
PSQL = sys.argv[4].split() if len(sys.argv) > 4 else None
def sql(q):
    return subprocess.run(PSQL + ["-At", "-c", q], capture_output=True, text=True, check=True).stdout
ROWS = ("SELECT 'prog', context_module_id, user_id, workflow_state, current_position, requirements_met, collapsed FROM context_module_progressions "
        "UNION ALL SELECT 'aua', 0, user_id, asset_code || '|' || asset_category || '|' || coalesce(asset_group_code,'') || '|' || coalesce(display_name,''), view_score::int, action_level, null FROM asset_user_accesses ORDER BY 1,2,3")
c = s["course"]
cases = [
    ("page", "url_show student http", f"/courses/{c}/modules/items/{s['t1']}", "student", 200),
    ("page", "url_show student new_tab", f"/courses/{c}/modules/items/{s['t2']}", "student", 200),
    ("page", "url_show teacher gated", f"/courses/{c}/modules/items/{s['t3']}", "teacher", 200),
    ("page", "url_show student gated", f"/courses/{c}/modules/items/{s['t3']}", "student", 200),
    ("page", "url_show student unlock_at", f"/courses/{c}/modules/items/{s['t4']}", "student", 200),
    ("page", "url_show outsider refused", f"/courses/{c}/modules/items/{s['t1']}", "outsider", 401),
]

same = diffs = 0
for kind, label, path, who, expect in cases:
    if kind == "page":
        sql("DELETE FROM context_module_progressions; DELETE FROM asset_user_accesses")
        ra = fetch(rails, path, who); rows_a = sql(ROWS)
        sql("DELETE FROM context_module_progressions; DELETE FROM asset_user_accesses")
        probs = check_html_page(label, path, who, expect)
        rows_b = sql(ROWS)
        # check_html_page fetched Rails again after the reset; compare Rust's rows to Rails' first run
        sql("DELETE FROM context_module_progressions; DELETE FROM asset_user_accesses")
        fetch(rails, path, who); rows_a2 = sql(ROWS)
        sql("DELETE FROM context_module_progressions; DELETE FROM asset_user_accesses")
        fetch(rust, path, who); rows_b = sql(ROWS)
        if rows_a2 != rows_b:
            probs.append(f"rows rails={rows_a2!r} rust={rows_b!r}")
    elif kind == "frag":
        probs = check_fragment(label, path, who, expect, is_json_bulk=False)
    else:
        probs = check_fragment(label, path, who, expect, is_json_bulk=True)
    if probs:
        diffs += 1
        print(f"DIFF [{label}] {who} {path}:")
        for p in probs:
            print("  " + p.replace("\n", "\n  "))
    else:
        same += 1
        print(f"OK   [{label}]")

# include[]=mastery_paths on the module items API (JSON)
for label, path, who in [
    ("items mastery_paths student", f"/api/v1/courses/{c}/modules/{s['m1']}/items?include[]=mastery_paths", "student"),
    ("items mastery_paths teacher", f"/api/v1/courses/{c}/modules/{s['m1']}/items?include[]=mastery_paths&include[]=content_details", "teacher"),
    ("items mastery_paths CR on, no rules", f"/api/v1/courses/{s['cr_course']}/modules/{s['cr_module']}/items?include[]=mastery_paths", "student"),
]:
    a = fetch(rails, path, who, accept="application/json")
    b = fetch(rust, path, who, accept="application/json")
    if a[0] == b[0] and json.loads(a[2]) == json.loads(b[2]):
        same += 1
        print(f"OK   [{label}]")
    else:
        diffs += 1
        print(f"DIFF [{label}] {a[0]} {b[0]}\n  rails {a[2][:600]}\n  rust  {b[2][:600]}")

print(f"\nSUMMARY: {same} of {same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs else 0)
