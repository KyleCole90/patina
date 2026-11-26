#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for wave 10 page-k5: K-5 calendar, discussions, assignments, and course tabs API."""
import difflib, html, json, re, sys, urllib.error, urllib.request

rails_url, rust_url, setup_path = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
s = json.load(open(setup_path))
U = s["users"]
CID = s["course"]
FCID = s["friendly_course"]
TID = s["topic"]
AID = s["assignment"]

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
    text = re.sub(r'"secure_params":"[^"]+"', '"secure_params":"<JWT>"', text)
    text = re.sub(r'"uuid":"[0-9a-f-]{36}"', '"uuid":"<UUID>"', text)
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
    for k in ("DEEP_LINKING_POST_MESSAGE_ORIGIN", "SESSION_TIMEOUT", "TIMEZONE_OFFSET", "asset_host", "ASSIGNMENT_SECURE_PARAMS"):
        env.pop(k, None)
    return env

CASES = [
    ("k5_cal_teacher", "/calendar", "kteacher", "html_env"),
    ("k5_cal_student", "/calendar", "kstudent", "html_env"),
    ("k5_cal2_teacher", "/calendar2", "kteacher", "html_env"),
    ("k5_disc_index_teacher", f"/courses/{CID}/discussion_topics", "kteacher", "html_env"),
    ("k5_disc_show_teacher", f"/courses/{CID}/discussion_topics/{TID}", "kteacher", "html_env"),
    ("k5_disc_show_student", f"/courses/{CID}/discussion_topics/{TID}", "kstudent", "html_env"),
    ("k5_disc_new_teacher", f"/courses/{CID}/discussion_topics/new", "kteacher", "html_env"),
    ("k5_disc_edit_teacher", f"/courses/{CID}/discussion_topics/{TID}/edit", "kteacher", "html_env"),
    ("k5_disc_outsider_refused", f"/courses/{CID}/discussion_topics/{TID}", "outsider", "status"),
    ("k5_asg_index_teacher", f"/courses/{CID}/assignments", "kteacher", "html_env"),
    ("k5_asg_index_friendly_teacher", f"/courses/{FCID}/assignments", "kteacher", "html_env"),
    ("k5_asg_index_student", f"/courses/{CID}/assignments", "kstudent", "html_env"),
    ("k5_asg_show_student", f"/courses/{CID}/assignments/{AID}", "kstudent", "html_env"),
    ("k5_asg_edit_teacher", f"/courses/{CID}/assignments/{AID}/edit", "kteacher", "html_env"),
    ("k5_asg_outsider_refused", f"/courses/{CID}/assignments/{AID}", "outsider", "status"),
    ("k5_groups_teacher", f"/courses/{CID}/groups", "kteacher", "html_env"),
    ("k5_groups_student", f"/courses/{CID}/groups", "kstudent", "html_env"),
    ("k5_groups_outsider_refused", f"/courses/{CID}/groups", "outsider", "status"),
    ("k5_tabs_api_teacher", f"/api/v1/courses/{CID}/tabs", "kteacher", "json"),
    ("k5_tabs_api_student", f"/api/v1/courses/{CID}/tabs", "kstudent", "json"),
    ("k5_tabs_api_outsider_refused", f"/api/v1/courses/{CID}/tabs", "outsider", "json"),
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
    if kind == "status":
        if ra[1].get("location") != ru[1].get("location"):
            errs.append(f"location rails={ra[1].get('location')!r} rust={ru[1].get('location')!r}")
    elif kind == "json":
        try:
            ja, jb = json.loads(ra[2]), json.loads(ru[2])
            if ja != jb:
                errs.append(f"json differs:\n  rails={str(ja)[:260]}\n  rust ={str(jb)[:260]}")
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
                errs.append(f"  ENV[{k}]: rails={str(ea.get(k))[:200]} | rust={str(eb.get(k))[:200]}")
        ha = re.sub(r'ENV = \{.*?\};\n', '', html.unescape(re.sub(r'<!--.*?-->', '', norm_html(ra[2]), flags=re.S)), flags=re.S)
        hb = re.sub(r'ENV = \{.*?\};\n', '', html.unescape(re.sub(r'<!--.*?-->', '', norm_html(ru[2]), flags=re.S)), flags=re.S)
        ha, hb = ws(ha).split(), ws(hb).split()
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
