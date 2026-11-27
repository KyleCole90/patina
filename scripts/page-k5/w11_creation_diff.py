#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for wave 11 page-k5: K-5 course creation settings & user_profile API."""
import difflib, html, json, re, sys, urllib.error, urllib.request

rails_url, rust_url, setup_path = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
s = json.load(open(setup_path))
U = s["users"]
SID = s["subject"]
PCID = s["plain_course"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def send(base, path, who=None, api=False):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json" if api else "text/html",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-12-08T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        if api:
            h["Authorization"] = f"Bearer {U[who]['token']}"
        else:
            h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym_id"])
    req = urllib.request.Request(base + path, headers=h, method="GET")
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
    text = re.sub(r'token=[^"&]+', 'token=<JWT>', text)
    text = re.sub(r'"uuid":"[0-9a-f-]{36}"', '"uuid":"<UUID>"', text)
    return text

from html.parser import HTMLParser

class CanonHTML(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.out = []
    def handle_starttag(self, tag, attrs):
        norm = []
        for k, v in attrs:
            if v is not None:
                v = " ".join(v.split())
            norm.append((k, "" if v is None else v))
        norm.sort()
        s = " ".join(f'{k}="{v}"' for k, v in norm)
        self.out.append(f"<{tag} {s}>" if s else f"<{tag}>")
    def handle_endtag(self, tag):
        self.out.append(f"</{tag}>")
    def handle_data(self, data):
        t = " ".join(data.split())
        if t:
            self.out.append(t)

def canon_html(text):
    text = re.sub(r'ENV = \{.*?\};\n', '', text, flags=re.S)
    text = re.sub(r'<!--.*?-->', '', text, flags=re.S)
    p = CanonHTML()
    p.feed(text)
    return p.out

def extract_env(html_text):
    m = re.search(r'ENV = (\{.*?\});\n', html_text, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in ("DEEP_LINKING_POST_MESSAGE_ORIGIN", "SESSION_TIMEOUT", "TIMEZONE_OFFSET", "asset_host"):
        env.pop(k, None)
    return env

CASES = [
    ("dash_k5_teacher_anywhere_false", "/", "kteacher", "html_env"),
    ("dash_k5_student_anywhere_false", "/", "kstudent", "html_env"),
    ("dash_plain_teacher_anywhere_false", "/", "plain", "html_env"),
    ("courses_k5_teacher_anywhere_false", "/courses", "kteacher", "html_env"),
    ("courses_plain_teacher_anywhere_false", "/courses", "plain", "html_env"),
    ("settings_k5_teacher_anywhere_false", f"/courses/{SID}/settings", "kteacher", "html_env"),
    ("settings_plain_teacher_anywhere_false", f"/courses/{PCID}/settings", "plain", "html_env"),
    ("profile_self_k5_teacher", f"/api/v1/users/{U['kteacher']['id']}/profile", "kteacher", "json"),
    ("profile_self_k5_classic", f"/api/v1/users/{U['kclassic']['id']}/profile", "kclassic", "json"),
    ("profile_self_plain", f"/api/v1/users/{U['plain']['id']}/profile", "plain", "json"),
    ("profile_other_by_teacher", f"/api/v1/users/{U['kstudent']['id']}/profile", "kteacher", "json"),
    ("profile_other_refused", f"/api/v1/users/{U['plain']['id']}/profile", "kstudent", "json"),
]

passed = 0
failed = 0
for label, path, who, kind in CASES:
    is_api = (kind == "json")
    ra = send(rails_url, path, who=who, api=is_api)
    ru = send(rust_url, path, who=who, api=is_api)
    errs = []
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    if kind == "json":
        try:
            ja, jb = json.loads(ra[2]), json.loads(ru[2])
            if ja != jb:
                errs.append(f"json differs:\n  rails={str(ja)[:280]}\n  rust ={str(jb)[:280]}")
        except Exception as ex:
            errs.append(f"json parse error: {ex}")
    elif kind == "html_env":
        ea, eb = extract_env(norm_html(ra[2])), extract_env(norm_html(ru[2]))
        if ea is None or eb is None:
            errs.append(f"missing ENV: rails={ea is not None} rust={eb is not None}")
        elif ea != eb:
            diff_keys = [k for k in sorted(set(ea) | set(eb)) if ea.get(k) != eb.get(k)]
            errs.append(f"ENV keys differ: {diff_keys[:10]}")
            for k in diff_keys[:5]:
                errs.append(f"  ENV[{k}]: rails={str(ea.get(k))[:260]} | rust={str(eb.get(k))[:260]}")
        ha = canon_html(norm_html(ra[2]))
        hb = canon_html(norm_html(ru[2]))
        if ha != hb:
            d = [l for l in difflib.unified_diff(ha, hb, "rails", "rust", n=0, lineterm="")][:30]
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
