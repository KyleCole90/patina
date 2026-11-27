#!/usr/bin/env python3
"""Gate 1 for Wave 11 quick wins:
- discussion_topics#new/#edit sis_settings
- wiki_pages#show missing wiki & non-existent / deleted page redirect + flash
- CanvasSanitize on wiki_pages_api, discussion_topics#create/#update, discussion_entries#update
- discussion_topic#update attachment publish sync
"""
import json, re, sys, urllib.request, urllib.error, urllib.parse

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]
nwc = s["no_wiki_course_id"]
tid = s["topic_id"]
atid = s["att_topic_id"]
hatid = s["hidden_att_topic_id"]
eid = s["entry_id"]
purl = s["page_url"]
durl = s["deleted_page_url"]
aurl = s["asg_page_url"]
daurl = s["da_asg_page_url"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def req(base, method, path, who, accept="application/json", body=None, cookie=None):
    h = {
        "Host": "www.example.com",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[who]),
    }
    data = None
    if body is not None:
        h["Content-Type"] = "application/json"
        data = json.dumps(body).encode("utf-8")
    if cookie:
        h["Cookie"] = cookie
    r_obj = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = OPENER.open(r_obj, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    raw = r.read().decode("utf-8", "replace")
    cookies = [sc.split(";", 1)[0] for sc in (r.headers.get_all("Set-Cookie") or [])]
    sess = next((x for x in cookies if x.startswith("_normandy_session=")), None)
    return r.status, r.headers.get("location"), raw, sess


def extract_env(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in ("JWT", "ASSIGNMENT_SECURE_PARAMS"):
        if k in env:
            env[k] = f"<{k}>"
    return env


def check_flash(cookie, who, course_id):
    _, _, body, _ = req(rails, "GET", f"/courses/{course_id}/discussion_topics", who, accept="text/html", cookie=cookie)
    env = extract_env(body) or {}
    return env.get("notices", [])


def norm_json(raw):
    d = json.loads(raw)
    if isinstance(d, dict):
        for k in ("id", "page_id", "created_at", "updated_at", "posted_at", "last_reply_at", "url", "html_url", "revision_id"):
            if k in d:
                d[k] = f"<{k}>"
        if isinstance(d.get("attachments"), list):
            for a in d["attachments"]:
                if isinstance(a, dict):
                    for k in ("updated_at", "modified_at"):
                        if k in a:
                            a[k] = f"<{k}>"
    return d


ok = 0
total = 0

def report(name, diffs, sa, sb):
    global ok, total
    total += 1
    same = not diffs
    ok += bool(same)
    print("SAME" if same else "DIFF", name, sa, sb, "; ".join(diffs))

# 1. HTML cases: sis_settings + missing wiki + non-existent / deleted page redirect
HTML_CASES = [
    ("sis_new_teacher", f"/courses/{c}/discussion_topics/new", "teacher"),
    ("sis_edit_teacher", f"/courses/{c}/discussion_topics/{tid}/edit", "teacher"),
    ("sis_edit_student_401", f"/courses/{c}/discussion_topics/{tid}/edit", "student"),
    ("wiki_nonexistent_teacher", f"/courses/{c}/pages/non-existant", "teacher"),
    ("wiki_nonexistent_student", f"/courses/{c}/pages/non-existant", "student"),
    ("wiki_deleted_student", f"/courses/{c}/pages/{durl}", "student"),
    ("wiki_deleted_teacher", f"/courses/{c}/pages/{durl}", "teacher"),
    ("wiki_missing_wiki_teacher", f"/courses/{nwc}/pages/fake-page", "teacher"),
    ("wiki_missing_wiki_student", f"/courses/{nwc}/pages/fake-page", "student"),
    ("wiki_linked_asg_teacher", f"/courses/{c}/pages/{aurl}", "teacher"),
    ("wiki_linked_asg_student", f"/courses/{c}/pages/{aurl}", "student"),
    ("wiki_linked_asg_edit_teacher", f"/courses/{c}/pages/{aurl}/edit", "teacher"),
    ("wiki_da_asg_student_allowed", f"/courses/{c}/pages/{daurl}", "student"),
    ("wiki_da_asg_student2_denied_302", f"/courses/{c}/pages/{daurl}", "student2"),
]
for name, path, who in HTML_CASES:
    ra = req(rails, "GET", path, who, accept="text/html")
    rb = req(rust, "GET", path, who, accept="text/html")
    diffs = []
    if ra[0] != rb[0]:
        diffs.append(f"status {ra[0]} != {rb[0]}")
    if ra[1] != rb[1]:
        diffs.append(f"location {ra[1]!r} != {rb[1]!r}")
    if ra[0] == 302:
        fa = check_flash(ra[3], who, c)
        fb = check_flash(rb[3], who, c)
        if fa != fb or not fa:
            diffs.append(f"flash {fa!r} != {fb!r}")
    else:
        ea, eb = extract_env(ra[2]), extract_env(rb[2])
        if ea != eb:
            ka, kb = set(ea or {}), set(eb or {})
            diffs.append(f"ENV only_rails={sorted(ka-kb)} only_rust={sorted(kb-ka)} val_diffs={[k for k in sorted(ka&kb) if ea[k]!=eb[k]]}")
    report(name, diffs, ra[0], rb[0])

# 2. API write cases: CanvasSanitize & attachment publish sync
RICH_HTML = '<div style="color: red; bacon: 1px;"><b>Hello</b> <a href="https://example.org" onclick="evil()">Link</a><script>alert(1)</script></div>'
API_CASES = [
    ("topic_create_sanitize", "POST", f"/api/v1/courses/{c}/discussion_topics", "teacher",
     {"title": "SanTopic", "message": RICH_HTML, "published": False}),
    ("topic_update_sanitize", "PUT", f"/api/v1/courses/{c}/discussion_topics/{tid}", "teacher",
     {"message": RICH_HTML}),
    ("entry_update_sanitize", "PUT", f"/api/v1/courses/{c}/discussion_topics/{tid}/entries/{eid}", "teacher",
     {"message": '<p><b>Updated</b> <script>x()</script><a href="https://example.org">ok</a></p>'}),
    ("page_create_sanitize", "POST", f"/api/v1/courses/{c}/pages", "teacher",
     {"wiki_page": {"title": "SanPage", "body": RICH_HTML, "published": True}}),
    ("page_update_sanitize", "PUT", f"/api/v1/courses/{c}/pages/{purl}", "teacher",
     {"wiki_page": {"body": RICH_HTML}}),
    ("topic_att_unpublish", "PUT", f"/api/v1/courses/{c}/discussion_topics/{atid}", "teacher",
     {"published": False}),
    ("topic_att_republish", "PUT", f"/api/v1/courses/{c}/discussion_topics/{atid}", "teacher",
     {"published": True}),
    ("topic_hidden_att_unpublish", "PUT", f"/api/v1/courses/{c}/discussion_topics/{hatid}", "teacher",
     {"published": False}),
    ("topic_att_student_403", "PUT", f"/api/v1/courses/{c}/discussion_topics/{atid}", "student",
     {"published": False}),
]
for name, method, path, who, payload in API_CASES:
    ra = req(rails, method, path, who, body=payload)
    rb = req(rust, method, path, who, body=payload)
    diffs = []
    if ra[0] != rb[0]:
        diffs.append(f"status {ra[0]} != {rb[0]}")
    try:
        ja, jb = norm_json(ra[2]), norm_json(rb[2])
        if ja != jb:
            ka, kb = set(ja) if isinstance(ja, dict) else set(), set(jb) if isinstance(jb, dict) else set()
            if isinstance(ja, dict) and isinstance(jb, dict):
                vdiff = {k: (ja[k], jb[k]) for k in sorted(ka & kb) if ja[k] != jb[k]}
                diffs.append(f"JSON only_rails={sorted(ka-kb)} only_rust={sorted(kb-ka)} val_diffs={vdiff}")
            else:
                diffs.append(f"JSON {ja!r} != {jb!r}")
    except Exception as e:
        diffs.append(f"parse err {e}: rails={ra[2][:120]!r} rust={rb[2][:120]!r}")
    report(name, diffs, ra[0], rb[0])

print(f"{ok} of {total} identical")
sys.exit(0 if ok == total else 1)
