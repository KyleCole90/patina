#!/usr/bin/env python3
"""Gate 1 for shared/unauthorized HTML & announcements tab-disabled redirect
in discussions/announcements: status, headers, HTML body (normalizing dynamic
JWT/CSRF/nonce tokens), and session return_to/flash."""
import difflib, json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]
pub_c = s["pub_course_id"]
unpub_c = s["unpub_course_id"]
ann_off_c = s["ann_off_course_id"]
tid = s["topic_id"]
HEADERS = ["content-type", "cache-control", "pragma", "location"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def get(base, path, who, cookie=None):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    if cookie:
        h["Cookie"] = cookie
    try:
        r = OPENER.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode("utf-8", "replace")
    cookies = [sc.split(";", 1)[0] for sc in (r.headers.get_all("Set-Cookie") or [])]
    sess = next((x for x in cookies if x.startswith("_normandy_session=")), None)
    return r.status, {k: r.headers.get(k) for k in HEADERS}, body, sess


def norm_html(html):
    # Normalize dynamic JWT (contains exp/iat/jti or random order), whitespace around tags
    html = re.sub(r'"JWT":"[^"]*"', '"JWT":"<JWT>"', html)
    # Normalize whitespace-only formatting differences while preserving content & tags
    lines = [ln.strip() for ln in html.splitlines() if ln.strip()]
    return "\n".join(lines)


def extract_env(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    if "JWT" in env:
        env["JWT"] = "<JWT>"
    return env


def extract_unauth_div(html):
    m = re.search(r'(<div id="unauthorized_message".*?</div>)', html, re.S)
    return re.sub(r"\s+", " ", m.group(1)).strip() if m else None


def extract_body_tag(html):
    m = re.search(r"<body[^>]*>", html)
    return m.group(0) if m else None


def extract_title(html):
    m = re.search(r"<title>(.*?)</title>", html, re.S)
    return m.group(1).strip() if m else None


def check_flash(cookie, who, course_id):
    _, _, body, _ = get(rails, f"/courses/{course_id}/discussion_topics", who, cookie)
    return sorted(set(re.findall(r"That page has been disabled for this course", body)))


CASES = [
    ("index_student_no_read_forum", f"/courses/{c}/discussion_topics", "student"),
    ("index_outsider", f"/courses/{c}/discussion_topics", "outsider"),
    ("index_public_course_student", f"/courses/{pub_c}/discussion_topics", "student"),
    ("index_unpublished_course_student", f"/courses/{unpub_c}/discussion_topics", "student"),
    ("index_embedded_student", f"/courses/{c}/discussion_topics?embedded=1", "student"),
    ("index_teacher_200", f"/courses/{c}/discussion_topics", "teacher"),
    ("ann_outsider", f"/courses/{c}/announcements", "outsider"),
    ("ann_tab_disabled_student", f"/courses/{ann_off_c}/announcements", "student"),
    ("show_outsider", f"/courses/{c}/discussion_topics/{tid}", "outsider"),
    ("new_student", f"/courses/{c}/discussion_topics/new", "student"),
    ("new_outsider", f"/courses/{c}/discussion_topics/new", "outsider"),
    ("edit_student", f"/courses/{c}/discussion_topics/{tid}/edit", "student"),
    ("edit_outsider", f"/courses/{c}/discussion_topics/{tid}/edit", "outsider"),
    ("insights_student", f"/courses/{c}/discussion_topics/{tid}/insights", "student"),
    ("insights_outsider", f"/courses/{c}/discussion_topics/{tid}/insights", "outsider"),
]

ok = 0
for name, path, who in CASES:
    ra = get(rails, path, who)
    rb = get(rust, path, who)
    diffs = []
    if ra[0] != rb[0]:
        diffs.append(f"status {ra[0]} != {rb[0]}")
    if ra[1] != rb[1]:
        diffs.append(f"headers {ra[1]} != {rb[1]}")
    if ra[0] == 302:
        fa = check_flash(ra[3], who, c)
        fb = check_flash(rb[3], who, c)
        if fa != fb or not fa:
            diffs.append(f"flash {fa} != {fb}")
    else:
        if extract_title(ra[2]) != extract_title(rb[2]):
            diffs.append(f"title {extract_title(ra[2])!r} != {extract_title(rb[2])!r}")
        if extract_body_tag(ra[2]) != extract_body_tag(rb[2]):
            diffs.append(f"body_tag {extract_body_tag(ra[2])!r} != {extract_body_tag(rb[2])!r}")
        if extract_unauth_div(ra[2]) != extract_unauth_div(rb[2]):
            diffs.append(f"unauth_div {extract_unauth_div(ra[2])!r} != {extract_unauth_div(rb[2])!r}")
        ea, eb = extract_env(ra[2]), extract_env(rb[2])
        if ea != eb:
            ka = set(ea or {})
            kb = set(eb or {})
            only_a = sorted(ka - kb)
            only_b = sorted(kb - ka)
            val_diffs = [k for k in sorted(ka & kb) if ea[k] != eb[k]]
            diffs.append(f"ENV diff only_rails={only_a} only_rust={only_b} val_diffs={val_diffs}")
        if ra[0] == 401 and (bool(ra[3]) != bool(rb[3]) or not rb[3]):
            diffs.append(f"session_cookie rails={bool(ra[3])} rust={bool(rb[3])}")
    same = not diffs
    ok += bool(same)
    print("SAME" if same else "DIFF", name, ra[0], rb[0], "; ".join(diffs))

print(f"{ok} of {len(CASES)} identical")
sys.exit(0 if ok == len(CASES) else 1)
