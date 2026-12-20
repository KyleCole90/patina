#!/usr/bin/env python3
"""Byte parity of the layout branches the 404 page doesn't reach: the
masquerade alert and bar, Student View, the dashboard footer and the
eportfolio wizard box. Each case is fetched from Rails and from Rust on the
same DB (seeded by seed.rb, ids in SEED_JSON). The page body between
`<div id="content"` and the last `</aside>` is page-specific, so a case
compares the layout around it: `head` (up to the content div) and `tail`
(from the last `</aside>`), byte for byte. `full` says whether the whole
document matched too.
Session cases log in through the server's own POST (masquerade, student
view) and send its session cookie on the GET.
Usage: layout_bytes.py RAILS_URL RUST_URL SEED_JSON [-v] [-k CASE] [--restore]
--restore snapshots canvas_test_$SLOT before replay and restores it for
each server. Mount metrics.yml as config/dynamic_settings.yml on both
servers for the consent and classic LAYOUT_VARIANT seeds."""
import difflib, http.cookies, json, os, re, sys, urllib.error, urllib.request

args = [a for a in sys.argv[1:] if not a.startswith("-")]
only = sys.argv[sys.argv.index("-k") + 1] if "-k" in sys.argv else None
if only in args:
    args.remove(only)
rails, rust, ids = args[0], args[1], json.load(open(args[2]))
VERBOSE = "-v" in sys.argv
NOW = "2026-12-05T15:30:00.000000Z"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw):
        return None


opener = urllib.request.build_opener(NoRedirect)


def req(base, method, path, who, cookie=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": NOW,
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Forgery": "0", "Accept": "text/html,application/xhtml+xml"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(ids[who + "_p"])
    if cookie:
        h["Cookie"] = cookie
    data = b"" if method == "POST" else None
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h, data=data, method=method), timeout=120)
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


# per-session values: the masked CSRF token and the session-bound ids
VOLATILE = [re.compile(p) for p in (r'(name="authenticity_token" value=")[^"]*', r'("AUTHENTICITY_TOKEN":")[^"]*',
                                     r'(content=")[A-Za-z0-9+/=_-]{40,}(?=" name="csrf-token")')]


def mask(body):
    for p in VOLATILE:
        body = p.sub(lambda m: m.group(1) + "<masked>", body)
    return body


def parts(body):
    i = body.find('<div id="content"')
    j = body.rfind("</aside>")
    return {"head": body[:i] if i >= 0 else body, "tail": body[j:] if j >= 0 else ""}


def cases():
    c, S, T, A = ids["course"], "student", "teacher", "admin"
    missing = f"/courses/{c}/assignments/999999"
    out = [
        ("keyboard", T, None, f"/courses/{c}/assignments"),
        ("profile", T, None, "/profile/settings"),
        ("missing template", A, None, "/styleguide?format=json"),
        ("footer: dashboard", S, None, "/"),
        ("footer: dashboard", T, None, "/"),
        ("footer: dashboard", A, None, "/"),
        ("masquerade: 404", A, f"/users/{ids['student']}/masquerade", missing),
        ("masquerade: assignments", A, f"/users/{ids['student']}/masquerade", f"/courses/{c}/assignments"),
        ("masquerade: dashboard", A, f"/users/{ids['student']}/masquerade", "/"),
        ("masquerade: course home", A, f"/users/{ids['student']}/masquerade", f"/courses/{c}"),
        ("student view: 404", T, f"/courses/{c}/student_view", missing),
        ("student view: assignments", T, f"/courses/{c}/student_view", f"/courses/{c}/assignments"),
        ("student view: course home", T, f"/courses/{c}/student_view", f"/courses/{c}"),
    ]
    if "eportfolio" in ids:
        out += [("wizard: eportfolio (owner)", S, None, f"/eportfolios/{ids['eportfolio']}"),
                ("wizard: eportfolio (viewer)", A, None, f"/eportfolios/{ids['eportfolio']}")]
    return out


def fetch(base, who, setup, path):
    cookie = None
    if setup:
        st, h, _ = req(base, "POST", setup, who)
        cookie = cookies_of(h)
        if st not in (200, 302):
            return st, f"setup {setup} answered {st}"
    st, _, body = req(base, "GET", path, who, cookie)
    return st, mask(body)


plan = [case for case in cases() if not only or only in f"{case[0]} [{case[1]}] {case[3]}"]
restore = "--restore" in sys.argv
if restore:
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    import gate_db
    slot = int(os.environ["SLOT"])
    db = f"canvas_test_{slot}"
    seed = gate_db.snapshot(db)


def replay(base):
    if restore:
        gate_db.restore(db, seed, slot + 1)
    pages = [fetch(base, who, setup, path) for _, who, setup, path in plan]
    rows = gate_db.tables(gate_db.snapshot(db)) if restore else {}
    return pages, rows


left, left_db = replay(rails)
right, right_db = replay(rust)
bad = 0
if restore:
    for table in sorted(left_db.keys() | right_db.keys()):
        columns, lhs = left_db.get(table, ("", []))
        _, rhs = right_db.get(table, ("", []))
        if lhs != rhs:
            bad += 1
            changed = {column for x, y in zip(lhs, rhs)
                       for column, a, b in zip(columns.split(", "), x.split("\t"), y.split("\t")) if a != b}
            print(f"DB diff {table} ({len(lhs)}/{len(rhs)} rows): {sorted(changed)}")
for (name, who, setup, path), (sa, a), (sb, b) in zip(plan, left, right):
    label = f"{name} [{who}] {path}"
    if os.environ.get("DUMP"):
        stem = os.path.join(os.environ["DUMP"], re.sub(r"\W+", "_", f"{name}_{who}").strip("_"))
        open(stem + ".rails.html", "w").write(a)
        open(stem + ".rust.html", "w").write(b)
    pa, pb = parts(a), parts(b)
    diff = [k for k in ("head", "tail") if pa[k] != pb[k]]
    if name == "missing template" and (sa != 500 or a != b):
        diff.append("document")
    if name == "profile":
        links = r'<a id="ot-sdk-link"[^>]*>.*?</a>'
        images = r'<img [^>]*src="([^"]*(?:delete|google_drive_icon|diigo_icon)[^"]*)"'
        if re.findall(images, a) != re.findall(images, b):
            diff.append("profile images")
        if re.findall(links, a) != re.findall(links, b):
            diff.append("profile consent")
    required = []
    if name == "keyboard" or name.endswith(": assignments"):
        required.append('id="keyboard_navigation"')
    if name.startswith(("masquerade:", "student view:")):
        required.extend(['id="fixed_bottom"', 'id="masquerade_bar"'])
        action = "stop_masquerading" if name.startswith("masquerade:") else "leave_student_view"
        required.append(f'class="Button {action}"')
    if name.startswith("wizard: eportfolio"):
        required.append('id="wizard_box"')
    if ids.get("variant") and name == "footer: dashboard" and who == "teacher":
        required.extend(["Open Source LMS", '"PENDO_APP_ID"'])
        if ids["variant"] == "classic":
            required.append('"EXPECTED_USAGE_METRICS_BEHAVIOR":"track_usage"')
        else:
            required.append('class="ot-sdk-show-settings"')
    if ids.get("variant") == "consent" and name == "profile":
        required.append('class="ot-sdk-show-settings btn button-sidebar-wide"')
    diff.extend(marker for marker in required if marker not in a or marker not in b)
    if sa != sb:
        diff.insert(0, "status")
    bad += bool(diff)
    print(("ok   " if not diff else "DIFF ") + f"{label} ({sa}/{sb}) full={'same' if a == b else 'differs'}"
          + (f" differ: {','.join(diff)}" if diff else ""))
    for k in diff:
        if k not in pa:
            continue
        d = list(difflib.unified_diff(pa[k].splitlines(), pb[k].splitlines(), "rails", "rust", n=1, lineterm=""))
        for line in d[2:(None if VERBOSE else 30)]:
            print("    " + line[:240])
    sys.stdout.flush()
print(f"{bad} differ")
sys.exit(1 if bad else 0)
