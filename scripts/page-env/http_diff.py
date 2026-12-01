#!/usr/bin/env python3
"""Gate 1 key-by-key ENV + INST + DOM + headers parity diff for page-env
helpers and wiki_pages HTML actions across viewers (teacher, student, admin,
observer, ta, anonymous).

Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON [--seed]
"""
import difflib, html.parser, json, re, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
SEED = "--seed" in sys.argv[4:]

c1 = setup["c1"]
c2 = setup["c2"]
c3 = setup["c3"]
c4 = setup["c4"]

# (role_or_None, path, cdn, expect_rust)
CASES = [
    # Course 1: LTI editor_button + wiki menu tools + 2 sections + mark-as-done
    ("teacher",  f"/courses/{c1}/pages", False, True),
    ("student",  f"/courses/{c1}/pages", False, True),
    ("admin",    f"/courses/{c1}/pages", False, True),
    ("observer", f"/courses/{c1}/pages", False, True),
    ("ta",       f"/courses/{c1}/pages", False, True),
    ("teacher",  f"/courses/{c1}/pages", True,  True),

    ("teacher",  f"/courses/{c1}/pages/{setup['c1_front']}", False, True),
    ("student",  f"/courses/{c1}/pages/{setup['c1_front']}", False, True),
    ("admin",    f"/courses/{c1}/pages/{setup['c1_front']}", False, True),
    ("observer", f"/courses/{c1}/pages/{setup['c1_front']}", False, True),
    ("teacher",  f"/courses/{c1}/pages/{setup['c1_front']}", True,  True),

    # Front page (/wiki) with front page set, and without (302)
    ("teacher",  f"/courses/{c1}/wiki", False, True),
    ("student",  f"/courses/{c1}/wiki", False, True),
    ("observer", f"/courses/{c1}/wiki", False, True),
    ("teacher",  f"/courses/{c3}/wiki", False, True),

    # Non-canonical numeric URL -> 302 redirect
    ("teacher",  f"/courses/{c1}/pages/{setup['c1_front_id']}", False, True),
    # Legacy /wiki/:id -> 301 redirect
    ("teacher",  f"/courses/{c1}/wiki/{setup['c1_front']}", False, True),

    # Draft (unpublished) page: teacher/admin see it, student gets 401 (fallback)
    ("teacher",  f"/courses/{c1}/pages/{setup['c1_draft']}", False, True),
    ("admin",    f"/courses/{c1}/pages/{setup['c1_draft']}", False, True),
    ("student",  f"/courses/{c1}/pages/{setup['c1_draft']}", False, False),

    # Student-editable page + mark-as-done module item (student sees mark-as-done button!)
    ("student",  f"/courses/{c1}/pages/{setup['c1_collab']}", False, True),
    ("student",  f"/courses/{c1}/pages/{setup['c1_collab']}?module_item_id={setup['c1_tag']}", False, True),
    ("teacher",  f"/courses/{c1}/pages/{setup['c1_collab']}", False, True),

    # Edit action: teacher, admin, ta, student on collab page, student blocked on teacher page (fallback)
    ("teacher",  f"/courses/{c1}/pages/{setup['c1_front']}/edit", False, True),
    ("admin",    f"/courses/{c1}/pages/{setup['c1_front']}/edit", False, True),
    ("ta",       f"/courses/{c1}/pages/{setup['c1_front']}/edit", False, True),
    ("teacher",  f"/courses/{c1}/pages/{setup['c1_front']}/edit", True,  True),
    ("student",  f"/courses/{c1}/pages/{setup['c1_collab']}/edit", False, True),
    ("student",  f"/courses/{c1}/pages/{setup['c1_front']}/edit", False, False),

    # Revisions action: teacher, admin, student on collab page, student blocked on teacher page (fallback)
    ("teacher",  f"/courses/{c1}/pages/{setup['c1_front']}/revisions", False, True),
    ("admin",    f"/courses/{c1}/pages/{setup['c1_front']}/revisions", False, True),
    ("student",  f"/courses/{c1}/pages/{setup['c1_collab']}/revisions", False, True),
    ("student",  f"/courses/{c1}/pages/{setup['c1_front']}/revisions", False, False),

    # Course 2: conditional_release=true, course dates, inherited sub-account settings
    # (disable_rce_media_uploads=true, allow_assign_to_differentiation_tags=true),
    # hidden files tab, default_wiki_editing_roles, public course (anonymous reachable)
    ("teacher",  f"/courses/{c2}/pages", False, True),
    ("student",  f"/courses/{c2}/pages", False, True),
    ("observer", f"/courses/{c2}/pages", False, True),
    (None,       f"/courses/{c2}/pages", False, False),
    ("teacher",  f"/courses/{c2}/pages/{setup['c2_page']}", False, True),
    ("student",  f"/courses/{c2}/pages/{setup['c2_page']}", False, True),
    ("observer", f"/courses/{c2}/pages/{setup['c2_page']}", False, True),
    (None,       f"/courses/{c2}/pages/{setup['c2_page']}", False, False),
    ("teacher",  f"/courses/{c2}/pages/{setup['c2_page']}/edit", False, True),
    ("student",  f"/courses/{c2}/pages/{setup['c2_page']}/edit", False, True),
    ("teacher",  f"/courses/{c2}/pages/{setup['c2_page']}/revisions", False, True),

    # Course 4: subaccount course (proves page/shell.rs lifts subaccount fallback)
    ("sub_teacher", f"/courses/{c4}/pages", False, True),
    ("sub_teacher", f"/courses/{c4}/pages/{setup['c4_page']}", False, True),
    ("sub_teacher", f"/courses/{c4}/pages/{setup['c4_page']}/edit", False, True),
]

HEADERS = [
    "content-type", "location", "cache-control", "pragma", "content-security-policy",
    "x-frame-options", "x-xss-protection", "x-content-type-options", "x-download-options",
    "x-permitted-cross-domain-policies", "referrer-policy", "strict-transport-security",
    "x-canvas-user-id",
]

VOLATILE_ATTRS = {("meta", "content"): re.compile(r"^[A-Za-z0-9+/=]{40,}$")}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedirect)


def fetch(base, role, path, cdn=False):
    headers = {
        "Host": "127.0.0.1:3000",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Reset": "1",
    }
    if role is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(setup[role])
    if cdn:
        headers["X-Canvas-Test-Cdn-Host"] = "canvas.instructure.com"
        headers["X-Canvas-Test-Host"] = "127.0.0.1:44444"
        headers["Accept-Language"] = "en-US,en;q=0.9"
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = opener.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    hdrs["set-cookie"] = "; ".join(r.headers.get_all("Set-Cookie") or [])
    return r.status, hdrs, r.read().decode("utf-8", errors="replace")


ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
INST_RE = re.compile(r"\n\s*INST = (\{.*?\});\n", re.S)


def extract_json(regex, page):
    m = regex.search(page)
    return json.loads(m.group(1)) if m else None


def normalize_env(env):
    """Normalize unordered DB lists (Rails has no ORDER BY on course_sections.active)."""
    if not isinstance(env, dict):
        return env
    env = dict(env)
    if isinstance(env.get("SECTION_LIST"), list):
        env["SECTION_LIST"] = sorted(env["SECTION_LIST"], key=lambda x: str(x.get("id", "")))
    return env


def json_diff(a, b, path="ENV"):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:200]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:200]}")
            else:
                out += json_diff(a[k], b[k], f"{path}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            out.append(f"{path}: len rails {len(a)} rust {len(b)}")
        for i, (xa, xb) in enumerate(zip(a, b)):
            out += json_diff(xa, xb, f"{path}[{i}]")
    elif a != b:
        out.append(f"{path}: rails {json.dumps(a)[:200]} rust {json.dumps(b)[:200]}")
    return out


class Tree(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.lines, self.depth, self.in_script = [], 0, None

    def handle_starttag(self, tag, attrs):
        parts = []
        for k, v in sorted(attrs):
            v = " ".join((v or "").split())
            if (tag, k) in VOLATILE_ATTRS and VOLATILE_ATTRS[(tag, k)].match(v):
                v = "<volatile>"
            parts.append(f'{k}="{v}"')
        self.lines.append("  " * self.depth + f"<{tag} {' '.join(parts)}>".replace(" >", ">"))
        if tag not in self.VOID:
            self.depth += 1
        self.in_script = tag if tag in ("script", "style") else None

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1

    def handle_endtag(self, tag):
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
        self.in_script = None

    def handle_data(self, data):
        text = " ".join(data.split())
        if not text:
            return
        if self.in_script == "script" and "ENV = {" in text:
            text = ENV_RE.sub("\nENV = <compared as JSON>;\n", data)
            text = INST_RE.sub("\nINST = <compared as JSON>;\n", text)
            text = " ".join(text.split())
        self.lines.append("  " * self.depth + json.dumps(text)[:300])

    def handle_comment(self, data):
        self.lines.append("  " * self.depth + f"<!--{' '.join(data.split())}-->")


def tree(page):
    t = Tree()
    t.feed(page)
    return t.lines


def seed(page):
    page = page.replace('"CAN_SET_TODO_DATE":true', '"CAN_SET_TODO_DATE":false', 1)
    page = page.replace('"RICH_CONTENT_CAN_UPLOAD_FILES":true', '"RICH_CONTENT_CAN_UPLOAD_FILES":false', 1)
    return page


served = same = differ = expected_rust_missed = 0
for role, path, cdn, expect_rust in CASES:
    label = role or "anon"
    # Note: do NOT pre-warm Rails before Rust so first-visit student badge count is tested too;
    # run Rust first for non-redirect HTML, then Rails (both see identical DB state for 2nd fetch).
    a = fetch(rails, role, path, cdn)
    b = fetch(rust, role, path, cdn)
    by_rust = rust_served(b[1])
    served += by_rust
    if expect_rust and not by_rust:
        expected_rust_missed += 1
    body_b = seed(b[2]) if SEED else b[2]
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    if a[0] in (301, 302):
        if a[1].get("location") != b[1].get("location"):
            problems.append(f"location: rails {a[1].get('location')!r} rust {b[1].get('location')!r}")
        if a[2] != body_b:
            print(f"  NOTE redirect body ({a[0]} {path}): rails={a[2]!r} rust={body_b!r}")
    else:
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"header {h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
        if ("_csrf_token=" in a[1].get("set-cookie", "")) != ("_csrf_token=" in b[1].get("set-cookie", "")):
            problems.append("_csrf_token cookie set by only one server")
        ia, ib = extract_json(INST_RE, a[2]), extract_json(INST_RE, body_b)
        if (ia is None) != (ib is None):
            problems.append(f"INST present: rails {ia is not None} rust {ib is not None}")
        elif ia is not None:
            problems += json_diff(ia, ib, "INST")
        ea, eb = extract_json(ENV_RE, a[2]), extract_json(ENV_RE, body_b)
        if (ea is None) != (eb is None):
            problems.append(f"ENV present: rails {ea is not None} rust {eb is not None}")
        elif ea is not None:
            problems += json_diff(normalize_env(ea), normalize_env(eb), "ENV")
        html_diff = list(difflib.unified_diff(tree(a[2]), tree(body_b), "rails", "rust", n=1, lineterm=""))
        problems += html_diff[2:]
    status = ("rust" if by_rust else "fallback") + (", cdn" if cdn else "")
    if problems:
        differ += 1
        print(f"DIFF {label:8s} {path} ({status})\n  " + "\n  ".join(problems[:80]))
    else:
        same += 1
        mark = " [!expected rust]" if (expect_rust and not by_rust) else ""
        print(f"same {label:8s} {path} ({status}){mark}")

print(f"{same}/{len(CASES)} same, {differ} differ, {served}/{len(CASES)} rendered by Rust (expected-rust missed: {expected_rust_missed})")
sys.exit(1 if (differ or expected_rust_missed) else 0)
