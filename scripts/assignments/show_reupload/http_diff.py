#!/usr/bin/env python3
"""Parity for the assignments#show grader sidebar (download dialog, re-upload form).
The sidebar is compared with whitespace collapsed: the existing Rust sidebar
template never matched Rails' ERB indentation. Usage: http_diff.py RAILS RUST FIXTURES"""
import json, re, sys, urllib.error, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

def fetch(base, path, who):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Pseudonym": str(fx[who])}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h), timeout=60)
        return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

def parts(html):
    html = re.sub(r'name="authenticity_token" value="[^"]*"', 'name="authenticity_token" value="X"', html)
    side = re.search(r'<aside id="right-side">(.*?)</aside>', html, re.S)
    side = re.sub(r"\s+", " ", side.group(1)).replace("> <", "><").strip() if side else None
    bundles = re.findall(r"\.push\('([a-z_0-9]+)'\)", html)
    m = re.search(r'ENV = (\{.*?\});\n', html, re.S)
    env = json.loads(m.group(1)) if m else {}
    for k in ("AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "current_user_roles"):
        env.pop(k, None)
    return {"side": side, "bundles": bundles, "env": env}

c = fx["course"]
cases = [(f"{a} {who}", who, f"/courses/{c}/assignments/{fx[a]}") for a in ("fresh", "downloaded") for who in ("teacher", "ta")]
ok = 0
for name, who, path in cases:
    sx, bx = fetch(rails, path, who)
    sy, by = fetch(rust, path, who)
    diffs = []
    if sx != sy:
        diffs.append(f"status {sx}/{sy}")
    elif sx == 200:
        px, py = parts(bx), parts(by)
        for k in px:
            if px[k] != py[k]:
                if k == "env":
                    diffs += [f"ENV[{ek}]" for ek in sorted(set(px[k]) | set(py[k])) if px[k].get(ek) != py[k].get(ek)]
                else:
                    diffs.append(f"{k}\n   rails={px[k]}\n   rust ={py[k]}")
    if diffs:
        print(f"DIFF {name}:\n  " + "\n  ".join(diffs))
    else:
        ok += 1
        print(f"ok   {name} ({sx})")
print(f"{ok} of {len(cases)} identical")
sys.exit(0 if ok == len(cases) else 1)
