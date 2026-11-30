#!/usr/bin/env python3
"""Wave 14 eportfolio parity: the shared page cases (page_diff.py's checker),
then paired write cases, each server on its own copy of the fixture."""
import json, re, sys, urllib.request, urllib.error
sys.argv, args = sys.argv[:1] + sys.argv[1:4], sys.argv[1:4]
import importlib.util, os
spec = importlib.util.spec_from_file_location("pd", os.path.join(os.path.dirname(__file__), "page_diff_lib.py"))
pd = importlib.util.module_from_spec(spec); spec.loader.exec_module(pd)
rails, rust, setup = args
s = json.load(open(setup)); pd.s = s
ok = total = 0
for c in s["pages"]:
    total += 1; ok += pd.check_page(*c, rails=rails, rust=rust)

def req(base, method, path, who=None, accept="application/json", data=None, cookie=None, xhr=True):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": pd.FROZEN_NOW, "X-Canvas-Test-Time-Frozen": "1"}
    if xhr: h["X-Requested-With"] = "XMLHttpRequest"
    if who: h["X-Canvas-Test-Pseudonym"] = str(s[f"{who}_p"])
    if cookie: h["Cookie"] = cookie
    if data is not None: h["Content-Type"] = "application/x-www-form-urlencoded"
    r = urllib.request.Request(base + path, headers=h, method=method, data=data.encode() if data is not None else None)
    try:
        x = pd.opener.open(r, timeout=30)
        return x.status, x.headers, x.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.headers, e.read().decode("utf-8", "replace")

def norm(body, k):
    p = s["pairs"][k]
    out = body
    for name, v in p.items():
        if name != "comment":
            out = re.sub(rf"(?<![\w.]){v}(?![\w%.])", f"<{name}>", out)
    # a page the request created has a new id on each server
    out = re.sub(r"(eportfolio_entry_|entries/)\d+", r"\1<new>", out)
    out = re.sub(r'"uuid":"[A-Za-z0-9]+"', '"uuid":"<uuid>"', out)
    out = re.sub(r'"id":\d+', '"id":<id>', out)
    return out

def paired(label, method, path_t, who, data=None, accept="application/json", xhr=True, page=False):
    global ok, total
    total += 1
    pa, pb = path_t.format(**s["pairs"]["a"]), path_t.format(**s["pairs"]["b"])
    a = req(rails, method, pa, who, accept, data, xhr=xhr)
    b = req(rust, method, pb, who, accept, data, xhr=xhr)
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    for hname in ["content-type", "cache-control", "pragma", "location"]:
        va, vb = a[1].get(hname), b[1].get(hname)
        if hname == "location" and va and vb:
            va, vb = norm(va, "a"), norm(vb, "b")
        if va != vb: probs.append(f"header {hname}: rails={va!r} rust={vb!r}")
    if page:
        da, db = pd.parse_page(norm(a[2], "a")), pd.parse_page(norm(b[2], "b"))
        if da != db:
            import difflib
            probs.append("\n".join(list(difflib.unified_diff(da[2], db[2], lineterm=""))[:40]) or f"title/class {da[:2]} {db[:2]}")
        ea, eb = pd.env_of(norm(a[2], "a")), pd.env_of(norm(b[2], "b"))
        probs += pd.env_diff(ea, eb)
    elif a[0] != 302 and norm(a[2], "a") != norm(b[2], "b"):
        probs.append(f"body rails={norm(a[2], 'a')[:400]}\n      rust ={norm(b[2], 'b')[:400]}")
    if probs:
        print(f"FAIL {label}:"); [print("  ", p) for p in probs]
    else:
        ok += 1; print(f"PASS {label} -> {b[0]}")

paired("empty category creates a page", "GET", "/eportfolios/{empty}/something", "owner", accept="text/html", xhr=False, page=True)
paired("empty category again (page exists)", "GET", "/eportfolios/{empty}/something", "owner", accept="text/html", xhr=False, page=True)
paired("export queues a zip", "GET", "/eportfolios/{export}/export?compile=1", "owner")
paired("export again (zip pending)", "GET", "/eportfolios/{export}/export?compile=1", "owner")
paired("export refused", "GET", "/eportfolios/{export}/export?compile=1", "other")
paired("export logged out", "GET", "/eportfolios/{export}/export?compile=1", None)
paired("delete form refused", "POST", "/eportfolios/{comments}", "other", data="_method=delete", accept="text/html", xhr=False, page=True)
paired("delete form", "POST", "/eportfolios/{export}", "owner", data="_method=delete", accept="text/html", xhr=False)
paired("comment delete refused", "POST", "/eportfolios/{comments}/entries/{entry}/comments/{comment}", "other", data="_method=delete")
paired("comment delete override", "POST", "/eportfolios/{comments}/entries/{entry}/comments/{comment}", "owner", data="_method=delete")

for label, who in [("recent submissions owner", "owner"), ("recent submissions other", "other")]:
    total += 1
    path = f"/eportfolios/{s['pub']}/recent_submissions?page=1&per_page=100"
    a, b = req(rails, "GET", path, who), req(rust, "GET", path, who)
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    for hname in ["content-type", "cache-control", "link"]:
        if a[1].get(hname) != b[1].get(hname): probs.append(f"header {hname}: rails={a[1].get(hname)!r} rust={b[1].get(hname)!r}")
    ja, jb = json.loads(a[2] or "null"), json.loads(b[2] or "null")
    if ja != jb:
        if isinstance(ja, list) and isinstance(jb, list) and len(ja) == len(jb):
            for i, (x, y) in enumerate(zip(ja, jb)):
                for k in sorted(set(x) | set(y)):
                    if x.get(k) != y.get(k): probs.append(f"[{i}].{k}: rails={json.dumps(x.get(k))[:200]} rust={json.dumps(y.get(k))[:200]}")
        else:
            probs.append(f"body rails={json.dumps(ja)[:600]}\n      rust ={json.dumps(jb)[:600]}")
    if probs: print(f"FAIL {label}:"); [print("  ", p) for p in probs]
    else: ok += 1; print(f"PASS {label} -> {b[0]} ({len(jb or [])} items)")

# the shared link: the verifier writes session[:eportfolio_ids], the next visit reads it
for label, base in [("rails", rails), ("rust", rust)]:
    pass
def chain(base):
    p = f"/eportfolios/{s['priv']}?verifier={s['priv_uuid']}"
    a = req(base, "GET", p, None, "text/html", xhr=False)
    cookies = [c.split(";")[0] for c in a[1].get_all("set-cookie") or []]
    sess = [c for c in cookies if c.startswith("_normandy_session=")]
    b = req(base, "GET", f"/eportfolios/{s['priv']}", None, "text/html", cookie="; ".join(sess[-1:]), xhr=False)
    return a, b, len(sess)
ra, rb, rn = chain(rails)
ua, ub, un = chain(rust)
for label, x, y in [("shared link with verifier", ra, ua), ("shared link session revisit", rb, ub)]:
    total += 1
    probs = []
    if x[0] != y[0]: probs.append(f"status rails={x[0]} rust={y[0]}")
    px, py = pd.parse_page(x[2]), pd.parse_page(y[2])
    if px != py:
        import difflib
        probs.append("\n".join(list(difflib.unified_diff(px[2], py[2], lineterm=""))[:40]) or f"title/class {px[:2]} {py[:2]}")
    probs += pd.env_diff(pd.env_of(x[2]), pd.env_of(y[2]))
    if probs: print(f"FAIL {label}:"); [print("  ", p) for p in probs]
    else: ok += 1; print(f"PASS {label} -> {y[0]}")
print(f"session cookies written: rails={rn} rust={un}")
print(f"\nResult: {ok}/{total} identical")
sys.exit(0 if ok == total else 1)
