#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for wave 7 page-k5 (K-5 users on the dashboard).
Diffs Rails vs Rust on status, relevant headers, and normalized response body.
Includes unauthorized user checks for every ported route."""
import difflib, html, json, re, sys, urllib.error, urllib.parse, urllib.request

rails_url, rust_url, setup_path = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
s = json.load(open(setup_path))
U = s["users"]
C = s["courses"]

API_HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def send(base, method, path, who=None, session=False, accept="application/json", body=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-12-08T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if accept:
        h["Accept"] = accept
    if who:
        if session:
            h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym_id"])
        else:
            h["Authorization"] = "Bearer " + U[who]["token"]
    data = None
    if body is not None:
        data = urllib.parse.urlencode(body, doseq=True).encode("utf-8")
        h["Content-Type"] = "application/x-www-form-urlencoded"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = opener.open(req, timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def norm_html(raw):
    text = raw.decode("utf-8", "replace")
    text = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="<CSRF>"', text)
    text = re.sub(r'<meta name="csrf-token" content="[^"]+"', '<meta name="csrf-token" content="<CSRF>"', text)
    text = re.sub(r'"nonce":"[^"]+"', '"nonce":"<NONCE>"', text)
    text = re.sub(r'nonce="[^"]+"', 'nonce="<NONCE>"', text)
    return text

def ws(text):
    # whitespace between and inside tags, and trailing in class attrs
    text = re.sub(r'class="([^"]*?)\s+"', r'class="\1"', text)
    return re.sub(r'\s+<', '<', re.sub(r'>\s+', '>', re.sub(r'\s+>', '>', text)))

def extract_env(html_text):
    m = re.search(r'ENV = (\{.*?\});\n', html_text, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in ("DEEP_LINKING_POST_MESSAGE_ORIGIN", "SESSION_TIMEOUT", "TIMEZONE_OFFSET", "asset_host"):
        env.pop(k, None)
    return env

# (label, method, path, who, session, kind)
CASES = [(f"dashboard_{w}", "GET", "/", w, True, "html_env") for w in U]
CASES += [(f"courses_{w}", "GET", "/courses", w, True, "html_env") for w in U]
CASES += [
    ("dashboard_planner_view_k5", "GET", "/?login_success=1", "kstudent", True, "html_env"),
    ("show_k5_dashboard", "GET", "/api/v1/show_k5_dashboard", "kstudent", False, "json"),
    ("dashboard_anon", "GET", "/", None, True, "status"),
    ("courses_anon", "GET", "/courses", None, True, "status"),
]

passed = 0
failed = 0
for label, method, path, who, sess, kind in CASES:
    accept = "text/html" if kind.startswith("html") or kind == "status" else "application/json"
    ra = send(rails_url, method, path, who=who, session=sess, accept=accept)
    ru = send(rust_url, method, path, who=who, session=sess, accept=accept)
    errs = []
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    if kind == "json":
        for h in API_HEADERS:
            if ra[1].get(h) != ru[1].get(h):
                errs.append(f"header {h}: rails={ra[1].get(h)!r} rust={ru[1].get(h)!r}")
        if ra[2] != ru[2]:
            try:
                ja, jb = json.loads(ra[2]), json.loads(ru[2])
                if ja != jb:
                    errs.append(f"json differs:\n  rails={json.dumps(ja)[:300]}\n  rust ={json.dumps(jb)[:300]}")
            except Exception as exc:
                errs.append(f"body differs ({exc}): rails={ra[2][:200]!r} rust={ru[2][:200]!r}")
    elif kind == "html_frag":
        if norm_html(ra[2]) != norm_html(ru[2]):
            errs.append(f"html frag differs:\n  rails={norm_html(ra[2])[:250]!r}\n  rust ={norm_html(ru[2])[:250]!r}")
    elif kind == "html_env":
        ea, eb = extract_env(norm_html(ra[2])), extract_env(norm_html(ru[2]))
        if ea is None or eb is None:
            errs.append(f"missing ENV: rails={ea is not None} rust={eb is not None}")
        elif ea != eb:
            diff_keys = [k for k in sorted(set(ea) | set(eb)) if ea.get(k) != eb.get(k)]
            errs.append(f"ENV keys differ: {diff_keys[:10]}")
            for k in diff_keys[:3]:
                errs.append(f"  ENV[{k}]: rails={str(ea.get(k))[:180]} | rust={str(eb.get(k))[:180]}")
        ha = re.sub(r'ENV = \{.*?\};\n', '', html.unescape(re.sub(r'<!--.*?-->', '', norm_html(ra[2]), flags=re.S)), flags=re.S)
        hb = re.sub(r'ENV = \{.*?\};\n', '', html.unescape(re.sub(r'<!--.*?-->', '', norm_html(ru[2]), flags=re.S)), flags=re.S)
        ha, hb = ws(ha).split(), ws(hb).split()
        if ha != hb:
            d = [l for l in difflib.unified_diff(ha, hb, "rails", "rust", n=0, lineterm="")][:40]
            errs.append("html differs:\n    " + "\n    ".join(x[:200] for x in d))
    if errs:
        failed += 1
        print(f"FAIL {label} ({method} {path}):")
        for e in errs:
            print(f"  {e}")
    else:
        passed += 1
        print(f"PASS {label}")

print(f"\nTOTAL: {passed}/{passed + failed} identical")
sys.exit(0 if failed == 0 else 1)
