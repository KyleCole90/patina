#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for wave 10 page-k5: K-5 observer links (/ and /courses/:id)."""
import difflib, html, json, re, sys, urllib.error, urllib.request

rails_url, rust_url, setup_path = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
s = json.load(open(setup_path))
U = s["users"]
C = s["courses"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def send(base, path, who=None, cookie=None):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-12-08T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym_id"])
    if cookie:
        h["Cookie"] = cookie
    req = urllib.request.Request(base + path, headers=h, method="GET")
    try:
        r = opener.open(req, timeout=20)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.headers.get_all("Set-Cookie") or [], r.read()

def norm_html(raw):
    text = raw.decode("utf-8", "replace")
    text = re.sub(r'authenticity_token" value="[^"]+"', 'authenticity_token" value="<CSRF>"', text)
    text = re.sub(r'<meta name="csrf-token" content="[^"]+"', '<meta name="csrf-token" content="<CSRF>"', text)
    text = re.sub(r'"nonce":"[^"]+"', '"nonce":"<NONCE>"', text)
    text = re.sub(r'nonce="[^"]+"', 'nonce="<NONCE>"', text)
    text = re.sub(r'token=[^"&]+', 'token=<JWT>', text)
    return text

def ws(text):
    text = re.sub(r'class="\s+', 'class="', text)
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

om_id = U["obs_multi"]["id"]
sa_id = U["student_a"]["id"]
sb_id = U["student_b"]["id"]
sp_id = U["student_plain"]["id"]

CASES = [
    ("obs_single_dash", "/", "obs_single", None, "html_env"),
    ("obs_single_subject", f"/courses/{C['k5_subj']}", "obs_single", None, "html_env"),
    ("obs_multi_dash_default", "/", "obs_multi", None, "html_env"),
    ("obs_multi_dash_cookie_b", "/", "obs_multi", f"k5_observed_user_for_{om_id}={sb_id}", "html_env"),
    ("obs_multi_dash_cookie_first_clears", "/", "obs_multi", f"k5_observed_user_for_{om_id}={sa_id}", "html_env"),
    ("obs_multi_dash_cookie_plain", "/", "obs_multi", f"k5_observed_user_for_{om_id}={sp_id}", "html_env"),
    ("obs_multi_subject_default", f"/courses/{C['k5_subj']}", "obs_multi", None, "html_env"),
    ("obs_multi_subject_cookie_b", f"/courses/{C['k5_subj']}", "obs_multi", f"k5_observed_user_for_{om_id}={sb_id}", "html_env"),
    ("obs_also_student_dash", "/", "obs_also_student", None, "html_env"),
    ("obs_also_student_subject", f"/courses/{C['k5_subj']}", "obs_also_student", None, "html_env"),
    ("outsider_refused_subject", f"/courses/{C['k5_subj']}", "outsider", None, "status"),
]

passed = 0
failed = 0
for label, path, who, cookie, kind in CASES:
    ra = send(rails_url, path, who=who, cookie=cookie)
    ru = send(rust_url, path, who=who, cookie=cookie)
    errs = []
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    sc_a = [c for c in ra[2] if "k5_observed_user_for_" in c]
    sc_b = [c for c in ru[2] if "k5_observed_user_for_" in c]
    if sc_a != sc_b:
        errs.append(f"k5_observed Set-Cookie rails={sc_a!r} rust={sc_b!r}")
    if kind == "status":
        if ra[1].get("location") != ru[1].get("location"):
            errs.append(f"location rails={ra[1].get('location')!r} rust={ru[1].get('location')!r}")
    elif kind == "html_env":
        ea, eb = extract_env(norm_html(ra[3])), extract_env(norm_html(ru[3]))
        if ea is None or eb is None:
            errs.append(f"missing ENV: rails={ea is not None} rust={eb is not None}")
        elif ea != eb:
            diff_keys = [k for k in sorted(set(ea) | set(eb)) if ea.get(k) != eb.get(k)]
            errs.append(f"ENV keys differ: {diff_keys[:10]}")
            for k in diff_keys[:5]:
                errs.append(f"  ENV[{k}]: rails={str(ea.get(k))[:200]} | rust={str(eb.get(k))[:200]}")
        ha = re.sub(r'ENV = \{.*?\};\n', '', html.unescape(re.sub(r'<!--.*?-->', '', norm_html(ra[3]), flags=re.S)), flags=re.S)
        hb = re.sub(r'ENV = \{.*?\};\n', '', html.unescape(re.sub(r'<!--.*?-->', '', norm_html(ru[3]), flags=re.S)), flags=re.S)
        ha, hb = ws(ha).split(), ws(hb).split()
        if ha != hb:
            d = [l for l in difflib.unified_diff(ha, hb, "rails", "rust", n=0, lineterm="")][:40]
            errs.append("html differs:\n    " + "\n    ".join(x[:200] for x in d))
    if errs:
        failed += 1
        print(f"FAIL {label} ({path}):")
        for e in errs:
            print(f"  {e}")
    else:
        passed += 1
        print(f"PASS {label}")

print(f"\nTOTAL: {passed}/{passed + failed} identical")
sys.exit(0 if failed == 0 else 1)
