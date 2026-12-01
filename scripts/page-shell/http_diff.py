#!/usr/bin/env python3
"""Gate 1 HTTP parity for page-shell Wave 5 targets.

Runs HTML page parity (status, headers, ENV JSON, normalized DOM) and API
parity (masquerade authorized/refused) against Rails and Rust on
the same DB state. Usage:
  python3 rust/scripts/page-shell/http_diff.py RAILS_URL RUST_URL SETUP_JSON [--only TAG]
"""
import difflib, html.parser, json, re, sys, urllib.error, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
ONLY = None
if "--only" in sys.argv[4:]:
    ONLY = sys.argv[sys.argv.index("--only") + 1]

HEADERS = [
    "content-type", "cache-control", "pragma", "content-security-policy",
    "x-frame-options", "x-xss-protection", "x-content-type-options",
    "x-download-options", "x-permitted-cross-domain-policies",
    "referrer-policy", "strict-transport-security", "x-canvas-user-id",
]
VOLATILE_ATTRS = {("meta", "content"): re.compile(r"^[A-Za-z0-9+/=]{40,}$")}
ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

OPENER = urllib.request.build_opener(NoRedirect)

def fetch(base, path, pseudonym=None, token=None, accept="text/html,application/xhtml+xml"):
    headers = {
        "Host": "127.0.0.1:3000",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
    }
    if pseudonym is not None:
        headers["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(base + path, headers=headers)
    try:
        r = OPENER.open(req)
    except urllib.error.HTTPError as e:
        r = e
    hdrs = {k.lower(): v for k, v in r.headers.items()}
    hdrs["set-cookie"] = "; ".join(r.headers.get_all("Set-Cookie") or [])
    return r.status, hdrs, r.read().decode("utf-8", errors="replace")

def env_of(page):
    m = ENV_RE.search(page)
    return json.loads(m.group(1)) if m else None

def env_diff(a, b, path="ENV"):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:160]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:160]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
    elif a != b:
        out.append(f"{path}: rails {json.dumps(a)[:160]} rust {json.dumps(b)[:160]}")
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
            text = " ".join(text.split())
        self.lines.append("  " * self.depth + json.dumps(text)[:300])
    def handle_comment(self, data):
        self.lines.append("  " * self.depth + f"<!--{' '.join(data.split())}-->")

def tree(page):
    t = Tree()
    t.feed(page)
    return t.lines

# (tag, label, path, kwargs, kind, expect_rust)
CASES = [
    ("prefs", "groups+prefs+upv profile", "/profile/communication", {"pseudonym": setup["student_groups_p"]}, "html", True),
    ("prefs", "groups+prefs+upv course", f"/courses/{setup['course_default']}/pages", {"pseudonym": setup["student_groups_p"]}, "html", True),
    ("prefs", "collapsed nav course", f"/courses/{setup['course_default']}/pages", {"pseudonym": setup["student_collapsed_p"]}, "html", True),
    ("badge", "student first badge count", f"/courses/{setup['course_default']}/pages", {"pseudonym": setup["student_badges_p"]}, "html", True),
    ("term", "non-default term subtitle", f"/courses/{setup['course_term']}/accessibility", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("lti", "quizzes2+post_grades lti tools", f"/courses/{setup['course_lti']}/accessibility", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("brand", "user in sub-account course", f"/courses/{setup['course_sub']}/pages", {"pseudonym": setup["student_sub_p"]}, "html", True),
    ("brand", "user in sub-account profile", "/profile/communication", {"pseudonym": setup["student_sub_p"]}, "html", True),
    ("crumbs", "sub-account depth 1", f"/accounts/{setup['sub1']}/outcomes", {"pseudonym": setup["admin_p"]}, "html", True),
    ("crumbs", "sub-account depth 3", f"/accounts/{setup['sub3']}/outcomes", {"pseudonym": setup["admin_p"]}, "html", True),
    ("crumbs", "sub-account depth 4 ellipsis", f"/accounts/{setup['sub4']}/outcomes", {"pseudonym": setup["admin_p"]}, "html", True),
    ("crumbs", "sub-account admin (no root read)", f"/accounts/{setup['sub1']}/outcomes", {"pseudonym": setup["sub_admin_p"]}, "html", True),
    ("help", "custom help link, account settings", f"/accounts/{setup['root']}/settings", {"pseudonym": setup["admin_p"]}, "html", True),
    ("help", "custom help link, student course", f"/courses/{setup['course_default']}/pages", {"pseudonym": setup["student_groups_p"]}, "html", True),
    ("root", "cross-root course pages, teacher", f"/courses/{setup['course_other']}/pages", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("root", "cross-root course page show, student", f"/courses/{setup['course_other']}/pages/page1", {"pseudonym": setup["student_groups_p"]}, "html", True),
    ("root", "cross-root course page edit, teacher", f"/courses/{setup['course_other']}/pages/page1/edit", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("root", "cross-root course home, teacher", f"/courses/{setup['course_other']}", {"pseudonym": setup["teacher_p"]}, "html", False),
    ("root", "cross-root course settings, teacher", f"/courses/{setup['course_other']}/settings", {"pseudonym": setup["teacher_p"]}, "html", False),
    ("root", "cross-root course quizzes, teacher", f"/courses/{setup['course_other']}/quizzes", {"pseudonym": setup["teacher_p"]}, "html", False),
    ("root", "cross-root course users, teacher", f"/courses/{setup['course_other']}/users", {"pseudonym": setup["teacher_p"]}, "html", False),
    ("root0", "same-root course quizzes, teacher", f"/courses/{setup['course_default']}/quizzes", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("root0", "same-root missing page edit, teacher", f"/courses/{setup['course_default']}/pages/bar/edit", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("root0", "same-root course users, teacher", f"/courses/{setup['course_default']}/users", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("root", "cross-root page show, domain root admin", f"/courses/{setup['course_other']}/pages/page1", {"pseudonym": setup["admin_p"]}, "html", False),
    ("root", "cross-root missing page edit, teacher", f"/courses/{setup['course_other']}/pages/bar/edit", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("root", "cross-root page revisions, teacher", f"/courses/{setup['course_other']}/pages/page1/revisions", {"pseudonym": setup["teacher_p"]}, "html", True),
    ("root", "cross-root course pages, outsider refused", f"/courses/{setup['course_other']}/pages", {"pseudonym": setup["student_sub_p"]}, "html", False),
    ("masq", "admin as_user_id student", f"/api/v1/release_notes/unread_count?as_user_id={setup['student_groups_id']}", {"token": setup["admin_token"], "accept": "application/json"}, "json", True),
    ("masq", "student as_user_id teacher (refused 401)", f"/api/v1/release_notes/unread_count?as_user_id={setup['teacher_id']}", {"token": setup["student_token"], "accept": "application/json"}, "json", True),
    ("masq", "admin as_user_id fake_student", f"/api/v1/release_notes/unread_count?as_user_id={setup['fake_student_id']}", {"token": setup["admin_token"], "accept": "application/json"}, "json", True),
]

same = differ = served = total = 0
for tag, label, path, kwargs, kind, expect_rust in CASES:
    if ONLY and tag != ONLY:
        continue
    total += 1
    if kind == "html":
        # For badge case, run Rust FIRST so Rust performs the first-visit creation!
        if tag == "badge":
            b = fetch(rust, path, **kwargs)
            a = fetch(rails, path, **kwargs)
        else:
            fetch(rails, path, **kwargs)
            a = fetch(rails, path, **kwargs)
            b = fetch(rust, path, **kwargs)
    else:
        a = fetch(rails, path, **kwargs)
        b = fetch(rust, path, **kwargs)
    by_rust = rust_served(b[1])
    served += by_rust
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    if kind == "html":
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"header {h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
        ea, eb = env_of(a[2]), env_of(b[2])
        if (ea is None) != (eb is None):
            problems.append(f"ENV present: rails {ea is not None} rust {eb is not None}")
        elif ea is not None:
            problems += env_diff(ea, eb)
        html_diff = list(difflib.unified_diff(tree(a[2]), tree(b[2]), "rails", "rust", n=1, lineterm=""))
        problems += html_diff[2:]
    elif kind == "json":
        try:
            ja, jb = json.loads(a[2]), json.loads(b[2])
            if ja != jb:
                problems.append(f"json rails {ja} rust {jb}")
        except Exception:
            if a[2] != b[2]:
                problems.append(f"body rails {a[2][:200]!r} rust {b[2][:200]!r}")
    if expect_rust and not by_rust:
        problems.append("expected served by Rust, got fallback")
    status = "rust" if by_rust else "fallback"
    if problems:
        differ += 1
        print(f"DIFF [{tag}] {label} ({status})\n  " + "\n  ".join(problems[:40]))
    else:
        same += 1
        print(f"same [{tag}] {label} ({status})")

print(f"{same}/{total} same, {differ} differ, {served}/{total} served by Rust")
sys.exit(1 if differ else 0)
