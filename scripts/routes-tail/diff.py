"""Gate 1 helper: send each (who, method, path) case to Rails and Rust on the same
DB state; compare status, Location, WWW-Authenticate, Cache-Control and body.
Cases may add a 5th item: a JSON body (dict) or form body (str).
Usage: diff.py RAILS RUST SETUP_JSON CASES_PY   (CASES_PY defines cases(s) -> list)"""
import json, re, sys, urllib.error, urllib.request, runpy
rails, rust, s = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
cases = runpy.run_path(sys.argv[4])["cases"](s)
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
op = urllib.request.build_opener(NoRedirect)
def send(base, who, method, path, accept, body=None):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if s.get("root"): h["X-Canvas-Test-Domain-Root-Account"] = str(s["root"])
    if who: h["X-Canvas-Test-Pseudonym"] = str(s[who])
    data = b"" if method != "GET" else None
    if isinstance(body, dict):
        data = json.dumps(body).encode(); h["Content-Type"] = "application/json"
    elif isinstance(body, str):
        data = body.encode(); h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, headers=h, method=method, data=data)
    try: r = op.open(req, timeout=60)
    except urllib.error.HTTPError as e: r = e
    b = r.read().decode("utf-8", "replace")
    hd = {k: r.headers.get(k) for k in ("Location", "WWW-Authenticate", "Cache-Control", "Link")}
    try:
        b = mask_activity(json.loads(b[9:] if b.startswith("while(1);") else b))
    except ValueError:
        if "<html" in b: b = html_view(b)
    return r.status, hd, b
def mask_activity(v):
    """`last_activity_at` is written after each server renders (Rails'
    `update_enrollment_last_activity_at`), so the second twin sees the first's write."""
    if isinstance(v, dict):
        return {k: ("<A>" if k in ("last_activity_at", "total_activity_time") else mask_activity(x)) for k, x in v.items()}
    if isinstance(v, list):
        return [mask_activity(x) for x in v]
    return v
VOLATILE = {"AUTHENTICITY_TOKEN", "REQUEST_ID", "timeZoneOffset", "ASSET_HOST", "page_view_update_url",
            "SENTRY_FRONTEND", "DATA_COLLECTION_ENDPOINT", "csp", "RAILS_ENVIRONMENT"}
def html_view(b):
    """Title, ENV minus per-request values, and the #content markup with tokens masked."""
    t = re.search(r"<title>(.*?)</title>", b, re.S)
    m = re.search(r"ENV = (\{.*?\});\n", b, re.S)
    try: env = {k: v for k, v in json.loads(m.group(1)).items() if k not in VOLATILE} if m else None
    except ValueError: env = "unparsed"
    c = re.search(r'<div id="content"[^>]*>(.*?)(?:<footer|<div id="right-side|</body>)', b, re.S)
    body = re.sub(r"\s+", " ", c.group(1) if c else "")
    body = re.sub(r'value="[A-Za-z0-9+/=_%-]{40,}"', 'value="<T>"', body)
    body = re.sub(r'nonce="[^"]*"', 'nonce=""', body)
    return {"title": t.group(1).strip() if t else None, "env": env, "content": body}
same = 0
for c in cases:
    who, method, path = c[:3]
    accept = (c[3] if len(c) > 3 else None) or "application/json"
    body = c[4] if len(c) > 4 else None
    x, y = send(rails, who, method, path, accept, body), send(rust, who, method, path, accept, body)
    ok = x == y; same += ok
    print("SAME" if ok else "DIFF", x[0], y[0], who, method, path)
    if not ok:
        for i, n in ((1, "headers"), (2, "body")):
            if x[i] != y[i]: print(f"  {n} rails {json.dumps(x[i])[:700]}\n  {n} rust  {json.dumps(y[i])[:700]}")
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
