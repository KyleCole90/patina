#!/usr/bin/env python3
"""Twin-fixture parity: each step goes to Rails with the "rails" twin's ids and to
Rust with the "rust" twin's ids; JSON responses are compared with each twin's ids
swapped for names. Usage: twin_diff.py RAILS RUST FIXTURES_JSON STEPS_PY
STEPS_PY defines `steps = [(name, method, path_fmt, body_dict_or_None, who)]` and may
define `mask = {"key", ...}` (keys whose values are masked) and `sort = {"key": "field"}`."""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, fx = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
cfg = {}
exec(open(sys.argv[4]).read(), cfg)
mask = {"created_at", "updated_at", "secure_params", "lti_context_id", "uuid", "url", "preview_url", "thumbnail_url", "posted_at", "modified_at", "last_reply_at", "delayed_post_at_x"} | cfg.get("mask", set())

VOLATILE_ENV = {"AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "current_user_roles", "DEEP_LINKING_POST_MESSAGE_ORIGIN"}

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)

def fmt(v, ids):
    if isinstance(v, dict):
        return {fmt(k, ids): fmt(x, ids) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return type(v)(fmt(x, ids) for x in v)
    if isinstance(v, str) and "{" in v:
        return re.sub(r"\{(\w+)\}", lambda m: str(ids.get(m.group(1), m.group(0))), v)
    return v

def send(base, side, method, path, body, who):
    body = fmt(body, fx[side])
    h = {"Host": "www.example.com", "Accept": cfg.get("accept", "application/json"), "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[side][who])
    data = None
    if isinstance(body, list):  # form pairs
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(body).encode()
    elif body is not None:
        h["Content-Type"] = "application/json"
        data = json.dumps(body).encode()
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=90)
        return r.status, r.read().decode(), r.headers.get("Location")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(), e.headers.get("Location")

def norm(side, text):
    ids = {v: f"<{k}>" for k, v in fx[side].items() if isinstance(v, int)}
    text = text.removeprefix("while(1);")
    try:
        body = json.loads(text)
    except ValueError:
        if cfg.get("extract"):
            m = re.search(cfg["extract"], text, re.S)
            text = re.sub(r"\s+", " ", m.group(0)) if m else "NO MATCH"
            for n, name in sorted(ids.items(), key=lambda kv: -len(str(kv[0]))):
                text = re.sub(rf"(?<![0-9A-Za-z]){n}(?![0-9A-Za-z])", name, text)
            return text
        if cfg.get("crumbs"):
            m = re.search(r'<nav id="breadcrumbs".*?</nav>', text, re.S)
            text = re.sub(r"\s+", " ", m.group(0)) if m else "NO CRUMBS"
            for n, name in sorted(ids.items(), key=lambda kv: -len(str(kv[0]))):
                text = re.sub(rf"(?<![0-9A-Za-z]){n}(?![0-9A-Za-z])", name, text)
            return text
        if cfg.get("full"):
            for pat in [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
                        r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'"current_user_roles":\[[^\]]*\]']:
                text = re.sub(pat, "VOL", text)
            text = re.sub(r"\s+", " ", text).strip()  # Rust pages drop the newline after </html>
            for n, name in sorted(ids.items(), key=lambda kv: -len(str(kv[0]))):
                text = re.sub(rf"(?<![0-9A-Za-z]){n}(?![0-9A-Za-z])", name, text)
            return text
        m = re.search(r'ENV = (\{.*?\});\n', text, re.S)
        if not m:
            return text
        body = json.loads(m.group(1))
        for k in VOLATILE_ENV | cfg.get("drop_env", set()):
            body.pop(k, None)
        if cfg.get("env_keys"):
            body = {k: body.get(k) for k in cfg["env_keys"]}
        if cfg.get("main"):
            mm = re.search(r'<div id="content" class="ic-Layout-contentMain" role="main">(.*?)<div id="right-side-wrapper"', text, re.S)
            sidem = re.search(r'<aside id="right-side">(.*?)</aside>', text, re.S)
            body = {"env": body, "main": re.sub(r"\s+", " ", mm.group(1) if mm else "").replace("> <", "><"),
                    "side": re.sub(r"\s+", " ", sidem.group(1) if sidem else "").replace("> <", "><")}
    ids = {v: f"<{k}>" for k, v in fx[side].items() if isinstance(v, int)}
    # a created record's own id (`new_id_paths = [("assignment", "id")]`)
    for path in cfg.get("new_id_paths", []):
        node = body
        for k in path[:-1]:
            node = node.get(k) if isinstance(node, dict) else None
        if isinstance(node, dict) and isinstance(node.get(path[-1]), int):
            ids.setdefault(node[path[-1]], "<new>")
    def walk(v, key=None):
        if isinstance(v, dict):
            return {(ids[int(k)] if isinstance(k, str) and k.isdigit() and int(k) in ids else k): walk(x, k) for k, x in v.items()}
        if isinstance(v, list):
            out = [walk(x) for x in v]
            f = cfg.get("sort", {}).get(key)
            if f == "*":
                return sorted(out, key=lambda x: json.dumps(x, sort_keys=True))
            return sorted(out, key=lambda x: json.dumps(x.get(f) if isinstance(x, dict) else x, sort_keys=True)) if f else out
        if key in mask and v is not None:
            return "X"
        if isinstance(v, int) and not isinstance(v, bool) and v in ids:
            return ids[v]
        if isinstance(v, str):
            for n, name in sorted(ids.items(), key=lambda kv: -len(str(kv[0]))):
                v = re.sub(rf"(?<![0-9A-Za-z]){n}(?![0-9A-Za-z])", name, v)
        return v
    return walk(body)

def field_diff(a, b, path=""):
    if isinstance(a, str) and isinstance(b, str) and a != b and len(a) > 200:
        i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        return [f"{path} @{i}: rails=...{a[max(0, i - 120):i + 160]} rust=...{b[max(0, i - 120):i + 160]}"]
    if isinstance(a, dict) and isinstance(b, dict):
        return [d for k in sorted(set(a) | set(b)) for d in field_diff(a.get(k), b.get(k), f"{path}.{k}")]
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        return [d for i, (x, y) in enumerate(zip(a, b)) for d in field_diff(x, y, f"{path}[{i}]")]
    return [] if a == b else [f"{path}: rails={json.dumps(a)[:200]} rust={json.dumps(b)[:200]}"]

steps = cfg["steps"]
ok = 0
for name, method, path, body, who in steps:
    a = send(rails, "rails", method, path.format(**fx["rails"]), body, who)
    b = send(rust, "rust", method, path.format(**fx["rust"]), body, who)
    na, nb = norm("rails", a[1]), norm("rust", b[1])
    loc = lambda side, l: norm(side, json.dumps(l)) if l else None
    if loc("rails", a[2]) != loc("rust", b[2]):
        na, nb = {"location": loc("rails", a[2])}, {"location": loc("rust", b[2])}
    if a[0] == b[0] and na == nb:
        ok += 1
        print(f"ok   {name} ({a[0]})")
    else:
        print(f"DIFF {name} ({a[0]}/{b[0]})")
        for d in field_diff(na, nb)[:12]:
            print(f"  {d}")
print(f"{ok} of {len(steps)} identical")
sys.exit(0 if ok == len(steps) else 1)
