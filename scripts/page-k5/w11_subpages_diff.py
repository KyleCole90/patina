#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for wave 11 page-k5: K-5 subject & homeroom course subpages."""
import difflib, html, json, re, sys, urllib.error, urllib.request

rails_url, rust_url, setup_path = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/"), sys.argv[3]
s = json.load(open(setup_path))
U = s["users"]
SID = s["subject"]
FID = s["friendly"]
HID = s["homeroom"]
TID = s["topic"]
HTID = s["hr_ann"]
AID = s["assignment"]
STUID = U["kstudent"]["id"]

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
    text = re.sub(r'"secure_params":"[^"]+"', '"secure_params":"<JWT>"', text)
    text = re.sub(r'"uuid":"[0-9a-f-]{36}"', '"uuid":"<UUID>"', text)
    text = re.sub(r'"lti_assignment_id":"[0-9a-f-]{36}"', '"lti_assignment_id":"<UUID>"', text)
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
    ("subj_disc_index_teacher", f"/courses/{SID}/discussion_topics", "kteacher", "html_env"),
    ("subj_disc_show_teacher", f"/courses/{SID}/discussion_topics/{TID}", "kteacher", "html_env"),
    ("subj_disc_show_student", f"/courses/{SID}/discussion_topics/{TID}", "kstudent", "html_env"),
    ("subj_disc_new_teacher", f"/courses/{SID}/discussion_topics/new", "kteacher", "html_env"),
    ("subj_disc_edit_teacher", f"/courses/{SID}/discussion_topics/{TID}/edit", "kteacher", "html_env"),
    ("subj_disc_outsider_refused", f"/courses/{SID}/discussion_topics/{TID}", "outsider", "status"),
    ("subj_ann_index_teacher", f"/courses/{SID}/announcements", "kteacher", "html_env"),
    ("hr_ann_index_redirect", f"/courses/{HID}/announcements", "kteacher", "status"),
    ("hr_disc_new_ann_teacher", f"/courses/{HID}/discussion_topics/new?is_announcement=true", "kteacher", "html_env"),
    ("hr_disc_new_topic_teacher", f"/courses/{HID}/discussion_topics/new", "kteacher", "html_env"),
    ("hr_disc_show_ann_teacher", f"/courses/{HID}/discussion_topics/{HTID}", "kteacher", "html_env"),
    ("hr_disc_edit_ann_teacher", f"/courses/{HID}/discussion_topics/{HTID}/edit", "kteacher", "html_env"),
    ("subj_asg_show_teacher", f"/courses/{SID}/assignments/{AID}", "kteacher", "html_env"),
    ("subj_asg_show_student", f"/courses/{SID}/assignments/{AID}", "kstudent", "html_env"),
    ("subj_asg_edit_teacher", f"/courses/{SID}/assignments/{AID}/edit", "kteacher", "html_env"),
    ("subj_asg_new_teacher", f"/courses/{SID}/assignments/new", "kteacher", "html_env"),
    ("subj_asg_outsider_refused", f"/courses/{SID}/assignments/{AID}", "outsider", "status"),
    ("subj_syllabus_teacher", f"/courses/{SID}/assignments/syllabus", "kteacher", "html_env"),
    ("subj_syllabus_student", f"/courses/{SID}/assignments/syllabus", "kstudent", "html_env"),
    ("friendly_syllabus_teacher", f"/courses/{FID}/assignments/syllabus", "kteacher", "html_env"),
    ("hr_syllabus_teacher", f"/courses/{HID}/assignments/syllabus", "kteacher", "html_env"),
    ("subj_sub_show_student", f"/courses/{SID}/assignments/{AID}/submissions/{STUID}", "kstudent", "html_env"),
    ("subj_sub_show_teacher", f"/courses/{SID}/assignments/{AID}/submissions/{STUID}", "kteacher", "html_env"),
    ("subj_sub_outsider_refused", f"/courses/{SID}/assignments/{AID}/submissions/{STUID}", "outsider", "status"),
    ("hr_home_teacher", f"/courses/{HID}", "kteacher", "html_env"),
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
