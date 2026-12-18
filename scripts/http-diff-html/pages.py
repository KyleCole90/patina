#!/usr/bin/env python3
"""Rendered-page parity: GETs the main non-API pages as each role from Rails and
from Rust on the same DB state and compares what the browser acts on: status,
redirect target, the js_env ENV hash, <title>, JS bundles, script srcs,
stylesheets, flash notices (ENV.notices on the followed page) and the
security headers. Rails answers each case twice; a field that differs between
those two answers is volatile and masked (and listed with -v).
Usage: pages.py RAILS_URL RUST_URL SEED_JSON [-v] [-k CASE_SUBSTRING] [--md OUT.md]"""
import base64, http.cookies, json, re, sys, urllib.error, urllib.request

args = [a for a in sys.argv[1:] if not a.startswith("-")]
rails, rust, ids = args[0], args[1], json.load(open(args[2]))
VERBOSE = "-v" in sys.argv
only = sys.argv[sys.argv.index("-k") + 1] if "-k" in sys.argv else None
md = sys.argv[sys.argv.index("--md") + 1] if "--md" in sys.argv else None
if only in args: args.remove(only)
if md in args: args.remove(md)
NOW = "2026-12-05T15:30:00.000000Z"

# headers whose values change per request on either server
NOISE = {"date", "etag", "x-request-cost", "x-runtime", "x-request-context-id", "x-session-id", "x-canvas-meta",
         "x-rate-limit-remaining", "content-length", "server", "connection", "transfer-encoding", "keep-alive",
         "x-request-id", "set-cookie", "location"}

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)

def get(base, path, who, cookie=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1", "Accept": "text/html,application/xhtml+xml"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(ids[who + "_p"])
    if cookie:
        h["Cookie"] = cookie
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers, r.read().decode("utf-8", "replace")

def cookies_of(headers):
    jar = http.cookies.SimpleCookie()
    for v in headers.get_all("set-cookie") or []:
        try:
            jar.load(v)
        except http.cookies.CookieError:
            pass
    return "; ".join(f"{k}={m.value}" for k, m in jar.items())

def cookie_shape(headers):
    """Cookie names and attributes, not values."""
    out = []
    for v in headers.get_all("set-cookie") or []:
        name, _, rest = v.partition("=")
        attrs = sorted(a.strip().lower().split("=")[0] for a in rest.split(";")[1:])
        out.append(f"{name}; {'; '.join(attrs)}")
    return sorted(out)

def jwt_claims(m):
    """A signed token in a redirect: compare its claims, minus the random id."""
    raw = m.group(1) + "=" * (-len(m.group(1)) % 4)
    claims = json.loads(base64.urlsafe_b64decode(raw))
    claims.pop("jti", None)
    return "JWT" + json.dumps(claims, sort_keys=True)

def features(resp, base):
    status, headers, body = resp
    f = {"status": status}
    loc = headers.get("location")
    if loc:
        f["location"] = re.sub(r"eyJ[\w-]+\.(eyJ[\w-]+)\.[\w-]+", jwt_claims,
                               loc.replace(base, "").replace("http://www.example.com", ""))
    for k in sorted({k.lower() for k in headers.keys()} - NOISE):
        f["h:" + k] = headers.get(k)
    f["cookies"] = cookie_shape(headers)
    m = re.search(r"<title>(.*?)</title>", body, re.S)
    f["title"] = m.group(1).strip() if m else None
    f["bundles"] = re.findall(r"\.push\('([^']+)'\)", body)
    f["scripts"] = re.findall(r'<script[^>]*\ssrc="([^"]+)"', body)
    f["styles"] = re.findall(r'<link[^>]*rel="stylesheet"[^>]*href="([^"]+)"', body)
    m = re.search(r"ENV = (\{.*?\});\n", body, re.S)
    env = None
    if m:
        try:
            env = json.loads(m.group(1))
        except ValueError:
            env = "UNPARSEABLE"
    f["env"] = env
    return f

def flat(v, path=""):
    """Leaf paths -> values, so a diff names the exact ENV key."""
    if isinstance(v, dict):
        if not v:
            return {path: {}}
        out = {}
        for k, x in v.items():
            out.update(flat(x, f"{path}.{k}" if path else k))
        return out
    if isinstance(v, list) and v and any(isinstance(x, (dict, list)) for x in v):
        out = {}
        for i, x in enumerate(v):
            out.update(flat(x, f"{path}[{i}]"))
        return out
    return {path: v}

def leaves(f):
    out = {}
    for k, v in f.items():
        if k == "env":
            for p, x in (flat(v) if isinstance(v, dict) else {"": v}).items():
                out["ENV." + p if p else "ENV"] = x
        else:
            out[k] = v
    return out

def case_list():
    c, a = ids["course"], ids["asg"]
    S, T, A = "student", "teacher", "admin"
    pages = [
        ("dashboard", "/", [S, T, A]),
        ("courses", "/courses", [S, T, A]),
        ("course home", f"/courses/{c}", [S, T, A]),
        ("modules", f"/courses/{c}/modules", [S, T]),
        ("assignments", f"/courses/{c}/assignments", [S, T, A]),
        ("assignment", f"/courses/{c}/assignments/{a}", [S, T]),
        ("assignment edit", f"/courses/{c}/assignments/{a}/edit", [T]),
        ("syllabus", f"/courses/{c}/assignments/syllabus", [S, T]),
        ("gradebook", f"/courses/{c}/gradebook", [T, A]),
        ("grades (student)", f"/courses/{c}/grades", [S]),
        ("grades (global)", "/grades", [S, T]),
        ("speedgrader", f"/courses/{c}/gradebook/speed_grader?assignment_id={a}", [T]),
        ("discussions", f"/courses/{c}/discussion_topics", [S, T]),
        ("discussion", f"/courses/{c}/discussion_topics/{ids['topic']}", [S, T]),
        ("announcements", f"/courses/{c}/announcements", [S, T]),
        ("pages", f"/courses/{c}/pages", [S, T]),
        ("page", f"/courses/{c}/pages/{ids['page']}", [S, T]),
        ("quizzes", f"/courses/{c}/quizzes", [S, T]),
        ("files (course)", f"/courses/{c}/files", [S, T]),
        ("file", f"/courses/{c}/files/{ids['att']}", [S, T]),
        ("files (user)", "/files", [S]),
        ("course settings", f"/courses/{c}/settings", [T, A]),
        ("people", f"/courses/{c}/users", [S, T]),
        ("course user", f"/courses/{c}/users/{ids['student']}", [T]),
        ("account", f"/accounts/{ids['root']}", [A]),
        ("account settings", f"/accounts/{ids['root']}/settings", [A]),
        ("account users", f"/accounts/{ids['root']}/users", [A]),
        ("sub account", f"/accounts/{ids['sub']}", [A]),
        ("user page", f"/users/{ids['student']}", [A]),
        ("profile", "/profile", [S, T]),
        ("profile settings", "/profile/settings", [S, T, A]),
        ("notifications", "/profile/communication", [S]),
        ("about user", f"/about/{ids['student']}", [T]),
        ("calendar", "/calendar", [S, T]),
        ("inbox", "/conversations", [S, T]),
        # refusals and redirects
        ("settings as student", f"/courses/{c}/settings", [S]),
        ("gradebook as student", f"/courses/{c}/gradebook", [S]),
        ("other course as student", f"/courses/{ids['other']}", [S]),
        ("account as teacher", f"/accounts/{ids['root']}", [T]),
        ("missing assignment", f"/courses/{c}/assignments/999999", [T]),
        ("missing course", "/courses/999999", [T]),
        # flash notices: each redirects to a page that shows ENV.notices
        ("deleted assignment", f"/courses/{c}/assignments/{ids['asg_del']}", [S, T]),
        ("deleted topic", f"/courses/{c}/discussion_topics/{ids['topic_del']}", [S, T]),
        ("deleted quiz", f"/courses/{c}/quizzes/{ids['quiz_del']}", [S, T]),
        ("page edit as student", f"/courses/{c}/pages/{ids['page']}/edit", [S]),
        ("page revisions as student", f"/courses/{c}/pages/{ids['page']}/revisions", [S]),
        ("missing page", f"/courses/{c}/pages/no-such-page", [S, T]),
    ]
    out = [(name, who, path, True) for name, path, whos in pages for who in whos]
    # logged out: redirects with a flash, followed once with the returned cookies
    for name, path in [("course home", f"/courses/{c}"), ("dashboard", "/"), ("profile", "/profile"),
                       ("calendar", "/calendar"), ("inbox", "/conversations"),
                       ("account", f"/accounts/{ids['root']}"), ("gradebook", f"/courses/{c}/gradebook"),
                       ("assignment", f"/courses/{c}/assignments/{a}")]:
        out.append((name, None, path, True))
    return out

def run(base, who, path, follow):
    r = get(base, path, who)
    f = features(r, base)
    # follow the redirect chain with the cookies it sets, like a browser
    jar, hop = {}, 0
    same_host = lambda r: (r[1].get("location") or "").replace("http://www.example.com", "").startswith("/")
    while follow and hop < 4 and r[0] in (301, 302, 303) and same_host(r):
        hop += 1
        jar.update(dict(kv.split("=", 1) for kv in cookies_of(r[1]).split("; ") if "=" in kv))
        loc = r[1]["location"].replace("http://www.example.com", "")
        r = get(base, loc, who, "; ".join(f"{k}={v}" for k, v in jar.items()))
        nf = features(r, base)
        f[f"hop{hop}.status"] = nf["status"]
        f[f"hop{hop}.location"] = nf.get("location")
        f[f"hop{hop}.title"] = nf["title"]
        f[f"hop{hop}.notices"] = nf["env"].get("notices") if isinstance(nf["env"], dict) else None
    return leaves(f)

rows, total_diff = [], 0
for name, who, path, follow in case_list():
    label = f"{name} [{who or 'anon'}] {path}"
    if only and only not in label:
        continue
    a1, a2 = run(rails, who, path, follow), run(rails, who, path, follow)
    b = run(rust, who, path, follow)
    volatile = {k for k in set(a1) | set(a2) if a1.get(k) != a2.get(k)}
    diffs = [k for k in sorted(set(a1) | set(b)) if k not in volatile and a1.get(k) != b.get(k)]
    total_diff += bool(diffs)
    rows.append((name, who or "anon", a1.get("status"), b.get("status"), diffs))
    print(("ok   " if not diffs else "DIFF ") + f"{label} ({a1.get('status')}/{b.get('status')})")
    if VERBOSE and volatile:
        print("  volatile: " + ", ".join(sorted(volatile))[:400])
    for k in diffs[:40]:
        print(f"  {k}: rails={json.dumps(a1.get(k))[:300]} rust={json.dumps(b.get(k))[:300]}")
    if len(diffs) > 40:
        print(f"  ... {len(diffs) - 40} more")
    sys.stdout.flush()
print(f"{len(rows) - total_diff} of {len(rows)} identical")
if md:
    with open(md, "w") as fh:
        fh.write("| Page | Role | Rails | Rust | Differing fields |\n|---|---|---:|---:|---|\n")
        for name, who, sa, sb, diffs in rows:
            fh.write(f"| {name} | {who} | {sa} | {sb} | {', '.join(diffs[:8]) + (' ...' if len(diffs) > 8 else '') or 'none'} |\n")
sys.exit(0 if total_diff == 0 else 1)
