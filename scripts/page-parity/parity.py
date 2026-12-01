#!/usr/bin/env python3
"""Fetches each (role, path) page from the Rails and the Rust test servers on
the same database and reports every difference: the parsed ENV key by key,
then a normalized DOM diff of the whole document (scripts, styles, nav, and
content; whitespace collapsed, the ENV script compared as JSON instead).
Also reports when Rust handed the page to Rails instead of rendering it.

Usage: parity.py RAILS_URL RUST_URL SETUP_JSON [--seed]
  --seed  perturb each Rust page (one ENV value, one nav tab) to show the
          diff reports it. Exits 1 when anything differs."""
import difflib, html.parser, json, re, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
SEED = "--seed" in sys.argv[4:]

PATHS = ["/profile/communication", "/account_notifications"]
ROLES = ["student", "teacher", "admin", "nobody", "contrast"]
CASES = [(role, path, False) for path in PATHS for role in ROLES]
CASES += [(role, path, True) for path in PATHS for role in ROLES[:2]]
# course and account pages: the course has a custom tab order, hidden tabs
# and LTI tabs (setup.rb); students get Rails' 401 page, which Rust hands off
COURSE = f"/courses/{setup['course']}/accessibility"
ACCOUNT = f"/accounts/{setup['account']}/developer_keys"
CASES += [(role, COURSE, False) for role in ["teacher", "ta", "designer", "admin", "student"]]
CASES += [(role, ACCOUNT, False) for role in ["admin", "keymgr"]]
CASES += [("teacher", COURSE, True), ("admin", ACCOUNT, True)]
# blueprint master and child: the layout adds their bundles and ENV for a
# user who can manage the course, and nothing for a student
for c in ("master", "child"):
    CASES += [(role, f"/courses/{setup[c]}/accessibility", False) for role in ["teacher", "admin", "student"]]
# course home page (/courses/:id) across roles + blueprint master/child
CASES += [(role, f"/courses/{setup['course']}", False) for role in ["teacher", "admin", "student"]]
CASES += [("teacher", f"/courses/{setup['course']}", True)]
CASES += [("teacher", f"/courses/{setup['master']}", False), ("teacher", f"/courses/{setup['child']}", False)]

# response headers a page must send exactly as Rails does
HEADERS = ["content-type", "cache-control", "pragma", "content-security-policy", "x-frame-options",
           "x-xss-protection", "x-content-type-options", "x-download-options",
           "x-permitted-cross-domain-policies", "referrer-policy", "strict-transport-security",
           "x-canvas-user-id"]

# attributes whose values differ per response by design
VOLATILE_ATTRS = {("meta", "content"): re.compile(r"^[A-Za-z0-9+/=]{40,}$")}


def fetch(base, role, path, cdn=False):
    headers = {
        "Host": "127.0.0.1:3000",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(setup[role]),
    }
    if cdn:
        # what every selenium request carries (selenium_driver_setup.rb)
        headers["X-Canvas-Test-Cdn-Host"] = "canvas.instructure.com"
        # and HostUrl stubbed to the in-test proxy (external_server.rb)
        headers["X-Canvas-Test-Host"] = "127.0.0.1:44444"
        headers["Accept-Language"] = "en-US,en;q=0.9"
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    headers = {k.lower(): v for k, v in r.headers.items()}
    headers["set-cookie"] = "; ".join(r.headers.get_all("Set-Cookie") or [])
    return r.status, headers, r.read().decode()


ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)


def env_of(page):
    m = ENV_RE.search(page)
    return json.loads(m.group(1)) if m else None


def env_diff(a, b, path="ENV"):
    """Every key path whose value differs, with both values."""
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:200]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:200]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
    elif a != b:
        out.append(f"{path}: rails {json.dumps(a)[:200]} rust {json.dumps(b)[:200]}")
    return out


class Tree(html.parser.HTMLParser):
    """One line per element and text node, indented by depth."""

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
            text = " ".join(text.split())
        self.lines.append("  " * self.depth + json.dumps(text)[:300])

    def handle_comment(self, data):
        self.lines.append("  " * self.depth + f"<!--{' '.join(data.split())}-->")


def tree(page):
    t = Tree()
    t.feed(page)
    return t.lines


def seed(page):
    """The deliberate differences --seed injects into a Rust page (headers
    are seeded in the loop)."""
    page = page.replace('"help_link_name":"Help"', '"help_link_name":"Halp"', 1)
    return re.sub(r'<li class="section"><a id="files-link".*?</li>', "", page, count=1)


served = same = differ = 0
for role, path, cdn in CASES:
    fetch(rails, role, path, cdn)  # let Rails make any first-visit writes
    a, b = fetch(rails, role, path, cdn), fetch(rust, role, path, cdn)
    # Rails stamps every response it renders with a request context id
    by_rust = rust_served(b[1])
    served += by_rust
    body_b = seed(b[2]) if SEED else b[2]
    if SEED:
        b[1]["content-security-policy"] = "frame-ancestors *;"
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"header {h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if ("_csrf_token=" in a[1].get("set-cookie", "")) != ("_csrf_token=" in b[1].get("set-cookie", "")):
        problems.append("_csrf_token cookie set by only one server")
    ea, eb = env_of(a[2]), env_of(body_b)
    if (ea is None) != (eb is None):
        problems.append(f"ENV present: rails {ea is not None} rust {eb is not None}")
    elif ea is not None:
        problems += env_diff(ea, eb)
    html_diff = list(difflib.unified_diff(tree(a[2]), tree(body_b), "rails", "rust", n=1, lineterm=""))
    problems += html_diff[2:]
    status = ("rust" if by_rust else "fallback") + (", cdn" if cdn else "")
    if problems:
        differ += 1
        print(f"DIFF {role} {path} ({status})\n  " + "\n  ".join(problems[:80]))
    else:
        same += 1
        print(f"same {role} {path} ({status})")
print(f"{same} same, {differ} differ, {served}/{len(CASES)} rendered by Rust")
sys.exit(1 if differ else 0)
