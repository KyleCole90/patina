#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for `files-smalls` HTML pages.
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


def post_form(base, path, who, body):
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": "application/json",
        "Content-Type": "application/x-www-form-urlencoded",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": FROZEN_NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    req = urllib.request.Request(base + path, data=body.encode(), headers=h, method="POST")
    try:
        r = opener.open(req, timeout=20)
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")


def check_json_post(label, path, who, expect_status, body):
    a = post_form(rails, path, who, body)
    b = post_form(rust, path, who, body)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    for h in ("content-type", "cache-control", "pragma"):
        if a[1].get(h) != b[1].get(h):
            probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
    # Allowed: attachment ids come from a sequence the per-request reset does
    # not roll back, and the local store root is `./tmp` vs `tmp` (same dir).
    # The key, Policy and Signature derive from both.
    def norm(t):
        try:
            j = json.loads(t)
        except ValueError:
            return t
        up = j.get("upload_params") if isinstance(j, dict) else None
        if isinstance(up, dict) and "key" in up:
            up["key"] = re.sub(r"/0000/\d+/", "/0000/<id>/", up["key"].replace("/./", "/"))
            up["Policy"] = up["Signature"] = "<derived from key>"
        j.pop("error_report_id", None) if isinstance(j, dict) else None
        return json.dumps(j)
    a, b = (a[0], a[1], norm(a[2])), (b[0], b[1], norm(b[2]))
    try:
        ja, jb = json.loads(a[2]), json.loads(b[2])
        probs += env_diff(ja, jb, "body")[:20]
    except ValueError:
        if a[2] != b[2]:
            probs.append(f"body rails={a[2][:200]!r} rust={b[2][:200]!r}")
    return probs


def check_redirect(label, path, who, expect_status):
    a = fetch(rails, path, who)
    b = fetch(rust, path, who)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    if a[0] == b[0] == 302:
        for h in ("location", "content-type", "cache-control", "pragma", "x-canvas-user-id"):
            if a[1].get(h) != b[1].get(h):
                probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
        if a[2] != b[2]:
            probs.append(f"body rails={a[2][:200]!r} rust={b[2][:200]!r}")
    return probs


def check_json_get(label, path, who, expect_status):
    a = fetch(rails, path, who, accept="application/json")
    b = fetch(rust, path, who, accept="application/json")
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails={a[0]} rust={b[0]}")
    if b[0] != expect_status:
        probs.append(f"expected status {expect_status}, got {b[0]}")
    for h in ("content-type", "cache-control", "pragma"):
        if a[1].get(h) != b[1].get(h):
            probs.append(f"header {h}: rails={a[1].get(h)!r} rust={b[1].get(h)!r}")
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


c, e, bk = s["course"], s["empty"], s["banked"]
fp = lambda f: f"/courses/{c}/files/{s[f]}/file_preview?annotate=0"
ov = f"/api/v1/courses/{c}/content_migrations/{s['cm_ov']}/selective_data"
if mode == "legacy_import":
    cases = [
        ("page", "legacy import page teacher", f"/courses/{c}/content_migrations", "teacher", 200),
        ("page", "legacy import page empty course", f"/courses/{e}/content_migrations", "teacher", 200),
        ("page", "legacy import page admin", f"/courses/{c}/content_migrations", "admin", 200),
        ("page", "legacy import page course dates", f"/courses/{s['dated']}/content_migrations", "teacher", 200),
        ("page", "legacy import page student refused", f"/courses/{c}/content_migrations", "student", 401),
    ]
else:
    cases = [
        ("page", "import page teacher", f"/courses/{c}/content_migrations", "teacher", 200),
        ("page", "import page teacher empty course", f"/courses/{e}/content_migrations", "teacher", 200),
        ("page", "import page admin", f"/courses/{c}/content_migrations", "admin", 200),
        ("page", "import page course dates", f"/courses/{s['dated']}/content_migrations", "teacher", 200),
        ("page", "import page with bank (fallback)", f"/courses/{bk}/content_migrations", "teacher", 200),
        ("page", "import page student refused", f"/courses/{c}/content_migrations", "student", 401),
        ("json", "selective_data overview root", ov, "teacher", 200),
        ("json", "selective_data overview modules", f"{ov}?type=context_modules", "teacher", 200),
        ("json", "selective_data overview submodules", f"{ov}?type=submodules_I_00000", "teacher", 200),
        ("json", "selective_data overview assignments", f"{ov}?type=assignments", "teacher", 200),
        ("json", "selective_data overview discussions", f"{ov}?type=discussion_topics", "teacher", 200),
        ("json", "selective_data overview announcements", f"{ov}?type=announcements", "teacher", 200),
        ("json", "selective_data overview outcomes", f"{ov}?type=learning_outcomes", "teacher", 200),
        ("json", "selective_data overview attachments", f"{ov}?type=attachments", "teacher", 200),
        ("json", "selective_data overview student refused", ov, "student", 403),
        ("post", "course preflight teacher", f"/api/v1/courses/{c}/files", "teacher", 200,
         "name=a.txt&size=12&content_type=text%2Fplain"),
        ("post", "course preflight folder path", f"/api/v1/courses/{c}/files", "teacher", 200,
         "name=b.txt&size=3&parent_folder_path=new%20folder&on_duplicate=rename"),
        ("post", "course preflight student refused", f"/api/v1/courses/{c}/files", "student", 403,
         "name=a.txt&size=12"),
        ("post", "course preflight anonymous", f"/api/v1/courses/{c}/files", None, 401, "name=a.txt"),
        ("post", "course preflight missing course", "/api/v1/courses/999999999/files", "teacher", 404, "name=a.txt"),
        ("post", "user self preflight", "/api/v1/users/self/files", "student", 200,
         "name=me.png&size=40&content_type=image%2Fpng&parent_folder_path=my%20files%2Fconversation%20attachments"),
        ("post", "user self preflight no name (fallback)", "/api/v1/users/self/files", "student", 500, "size=40"),
        ("post", "user other preflight (fallback)", f"/api/v1/users/{s['teacher']}/files", "student", 403,
         "name=x.txt"),
        ("redir", "file_preview text teacher", fp("txt"), "teacher", 302),
        ("redir", "file_preview pdf student", fp("pdf"), "student", 302),
        ("redir", "file_preview html student", fp("htm"), "student", 302),
        ("redir", "file_preview locked teacher", fp("locked"), "teacher", 302),
        ("redir", "file_preview locked student (fallback)", fp("locked"), "student", 200),
        ("redir", "file_preview image (fallback)", fp("img"), "teacher", 200),
        ("redir", "file_preview no preview (fallback)", fp("bin"), "student", 200),
        ("redir", "file_preview anonymous (fallback)", fp("txt"), None, 401),
        ("redir", "file_preview outsider refused (fallback)", fp("txt"), "outsider", 401),
        ("redir", "file_preview wrong course (fallback)", f"/courses/{e}/files/{s['txt']}/file_preview", "teacher", 404),
    ]
same = diffs = 0
for kind, label, path, who, expect, *rest in cases:
    if kind == "post":
        probs = check_json_post(label, path, who, expect, rest[0])
    elif kind == "json":
        probs = check_json_get(label, path, who, expect)
    elif kind == "redir":
        probs = check_redirect(label, path, who, expect)
    elif kind == "page":
        probs = check_html_page(label, path, who, expect)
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

print(f"\nSUMMARY: {same} of {same + diffs} identical ({diffs} diffs)")
sys.exit(1 if diffs else 0)
