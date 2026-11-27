#!/usr/bin/env python3
"""Parity for assignments#peer_reviews (classic HTML).
Usage: http_diff.py RAILS_URL RUST_URL FIXTURES_JSON"""
import difflib, json, re, sys, urllib.error, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)

def fetch(base, path, who):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, r.headers.get("Location"), r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("Location"), e.read().decode("utf-8", "replace")

VOLATILE = ("AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "current_user_roles")
def parts(html):
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    env = json.loads(m.group(1)) if m else None
    for k in VOLATILE:
        (env or {}).pop(k, None)
    html = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="X"', html)
    title = re.search(r'<title>(.*?)</title>', html, re.S)
    body = re.search(r'<body class="([^"]*)"', html)
    main = re.search(r'<div id="content" class="ic-Layout-contentMain" role="main">(.*?)<div id="right-side-wrapper"', html, re.S)
    side = re.search(r'<aside id="right-side">(.*?)</aside>', html, re.S)
    crumbs = re.search(r"<nav id=\"breadcrumbs\".*?</nav>", html.replace("&#x2f;", "/"), re.S)
    g = lambda x, i=1: x.group(i) if x else None
    return {"env": env, "title": g(title), "body": g(body), "main": g(main), "side": g(side), "crumbs": g(crumbs, 0)}

c = fx["course"]
P = lambda a, q="": f"/courses/{c}/assignments/{fx[a]}/peer_reviews{q}"
cases = [
    ("teacher page 1", "teacher", P("asg")),
    ("teacher page 2", "teacher", P("asg", "?page=2")),
    ("teacher page 3 (empty)", "teacher", P("asg", "?page=3")),
    ("section-limited ta", "ta", P("asg")),
    ("group category", "teacher", P("asg_group")),
    ("no submissions", "teacher", P("asg_empty")),
    ("no peer reviews redirect", "teacher", P("asg_nopr")),
    ("automatic, not due", "teacher", P("asg_unsub")),
    ("rubric", "teacher", P("asg_rub")),
    ("student refused", "student", P("asg")),
    ("outsider refused", "outsider", P("asg")),
]
ok = 0
for name, who, path in cases:
    sx, lx, bx = fetch(rails, path, who)
    sy, ly, by = fetch(rust, path, who)
    diffs = []
    if sx != sy: diffs.append(f"status {sx}/{sy}")
    if lx != ly: diffs.append(f"loc {lx}/{ly}")
    if not diffs and sx == 200:
        px, py = parts(bx), parts(by)
        for k in px:
            if px[k] != py[k]:
                if k == "env":
                    for ek in sorted(set(px[k] or {}) | set(py[k] or {})):
                        if (px[k] or {}).get(ek) != (py[k] or {}).get(ek):
                            diffs.append(f"ENV[{ek}] rails={str((px[k] or {}).get(ek))[:200]} rust={str((py[k] or {}).get(ek))[:200]}")
                elif isinstance(px[k], str) and isinstance(py[k], str):
                    d = list(difflib.unified_diff(px[k].splitlines(), py[k].splitlines(), "rails", "rust", n=1, lineterm=""))
                    diffs.append(f"{k}:\n" + "\n".join(d[:40]))
                else:
                    diffs.append(f"{k} rails={str(px[k])[:200]} rust={str(py[k])[:200]}")
    if not diffs:
        ok += 1
        print(f"ok   {name} ({sx})")
    else:
        print(f"DIFF {name}:")
        for d in diffs[:8]: print(f"  {d}")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
