#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for wave 12 page-k5: horizon courses."""
import difflib, html, json, re, sys, urllib.error, urllib.request

rails_url, rust_url, setup_path = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
s = json.load(open(setup_path))
U = s["users"]
H, T, A, OFF, HR = s["horizon"], s["topic"], s["announcement"], s["off"], s["homeroom"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None

opener = urllib.request.build_opener(NoRedirect)

def send(base, path, who=None):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-12-08T12:00:00.000000Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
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
    ("modules_teacher", f"/courses/{H}/modules", "teacher", "html_env"),
    ("modules_student", f"/courses/{H}/modules", "student", "html_env"),
    ("modules_outsider_refused", f"/courses/{H}/modules", "outsider", "status"),
    ("topic_show_redirect", f"/courses/{H}/discussion_topics/{T}", "teacher", "status"),
    ("topic_show_outsider_refused", f"/courses/{H}/discussion_topics/{T}", "outsider", "status"),
    ("topic_edit_redirect", f"/courses/{H}/discussion_topics/{T}/edit", "teacher", "status"),
    ("topic_new_redirect", f"/courses/{H}/discussion_topics/new", "teacher", "status"),
    ("announcement_show", f"/courses/{H}/discussion_topics/{A}", "teacher", "html_env"),
    ("pages_index_teacher", f"/courses/{H}/pages", "teacher", "html_env"),
    ("syllabus_teacher", f"/courses/{H}/assignments/syllabus", "teacher", "html_env"),
    ("syllabus_student", f"/courses/{H}/assignments/syllabus", "student", "html_env"),
    ("settings_teacher", f"/courses/{H}/settings", "teacher", "html_env"),
    ("settings_student_refused", f"/courses/{H}/settings", "student", "status"),
    ("flag_off_modules", f"/courses/{OFF}/modules", "teacher", "html_env"),
    ("classic_syllabus_control", f"/courses/{s['classic']}/assignments/syllabus", "teacher", "html_env"),
    ("classic_announcement_control", f"/courses/{s['classic']}/discussion_topics/{s['classic_announcement']}", "teacher", "html_env"),
    ("plain_homeroom_settings", f"/courses/{HR}/settings", "teacher", "html_env"),
]

passed = 0
failed = 0
for label, path, who, kind in CASES:
    ra = send(rails_url, path, who=who)
    ru = send(rust_url, path, who=who)
    errs = []
    if ra[0] != ru[0]:
        errs.append(f"status rails={ra[0]} rust={ru[0]}")
    if kind == "status":
        if ra[1].get("location") != ru[1].get("location"):
            errs.append(f"location rails={ra[1].get('location')!r} rust={ru[1].get('location')!r}")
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
