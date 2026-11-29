#!/usr/bin/env python3
"""Parity for assignments#show outcome-linked rubric.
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
        if e.code == 302:
            cookie = any(v.startswith("_normandy_session=") for v in (e.headers.get_all("Set-Cookie") or []))
            return e.code, f"{e.headers.get('Location')} session_cookie={cookie}", ""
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

c, a = fx["course"], fx["asg"]
cases = [(f"{p} {who}", who, f"/courses/{c}/assignments/{a}{p}") for p in ("", "/rubric") for who in ("teacher", "admin", "student", "outsider")]
ok = 0
for name, who, path in cases:
    sx, lx, bx = fetch(rails, path, who)
    sy, ly, by = fetch(rust, path, who)
    diffs = []
    if sx != sy: diffs.append(f"status {sx}/{sy}")
    if lx != ly: diffs.append(f"loc {lx}/{ly}")
    if not diffs and sx == 200:
        px, py = parts(bx), parts(by)
        norm = lambda x: re.sub(r"\s+", " ", x or "").replace("> <", "><").strip()
        def at(a, b):
            i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
            return f"@{i}\n   rails=...{a[max(0, i - 150):i + 250]}\n   rust =...{b[max(0, i - 150):i + 250]}"
        if path.endswith("/rubric") and norm(bx) != norm(by):
            diffs.append("rubric partial " + at(norm(bx), norm(by)))
        if norm(px["main"]) != norm(py["main"]):
            diffs.append("main " + at(norm(px['main']), norm(py['main'])))
        if norm(px["side"]) != norm(py["side"]):
            diffs.append(f"side (whitespace collapsed)\n   rails={norm(px['side'])[:600]}\n   rust ={norm(py['side'])[:600]}")
        for k in [k for k in px if k == "env"]:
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
