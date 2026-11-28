#!/usr/bin/env python3
"""Gate 1 for group announcements/discussion_topics HTML pages:
compares status, headers, HTML structure, <body class=...>, <title>, bundles, and ENV."""
import difflib, json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
g = s["group_id"]
HEADERS = ["content-type", "cache-control", "pragma", "location"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def get(base, path, who):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[who]),
    }
    try:
        r = OPENER.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    body = r.read().decode("utf-8", "replace")
    return r.status, {k: r.headers.get(k) for k in HEADERS}, body


def norm_html(html):
    html = html.replace("&#x2f;", "/")
    # allowed difference: whitespace between tags after the student view button (layout)
    html = re.sub(r"</a>\s+<div id=\"(mobile-)?top-nav-tools-mount-point\"", r'</a><div id="\1top-nav-tools-mount-point"', html)
    html = re.sub(r'"JWT":"[^"]*"', '"JWT":"<JWT>"', html)
    html = re.sub(r'"ASSIGNMENT_SECURE_PARAMS":"[^"]*"', '"ASSIGNMENT_SECURE_PARAMS":"<ASP>"', html)
    html = re.sub(r'token=[A-Za-z0-9_.-]+', 'token=<TOK>', html)
    html = re.sub(r'ENV = \{.*?\};', 'ENV = <ENV>;', html, flags=re.S)
    lines = [ln.strip() for ln in html.splitlines() if ln.strip()]
    return "\n".join(lines)


def extract_unauth_div(html):
    m = re.search(r'(<div id="unauthorized_message".*?</div>)', html, re.S)
    return re.sub(r"\s+", " ", m.group(1)).strip() if m else None


def extract_body_tag(html):
    m = re.search(r"<body[^>]*>", html)
    return m.group(0) if m else None


def extract_title(html):
    m = re.search(r"<title>(.*?)</title>", html, re.S)
    return m.group(1).strip() if m else None


def extract_env(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    for k in ("JWT", "ASSIGNMENT_SECURE_PARAMS"):
        if k in env:
            env[k] = f"<{k}>"
    return env


CASES = [
    ("ann_index_student", f"/groups/{g}/announcements", "student"),
    ("ann_index_teacher", f"/groups/{g}/announcements", "teacher"),
    ("ann_index_other_401", f"/groups/{g}/announcements", "other"),
    ("ann_index_outsider_401", f"/groups/{g}/announcements", "outsider"),
    ("topics_index_student", f"/groups/{g}/discussion_topics", "student"),
    ("topics_index_teacher", f"/groups/{g}/discussion_topics", "teacher"),
    ("topics_index_root", f"/groups/{g}/discussion_topics?root_discussion_topic_id={s['root_topic_id']}", "student"),
    ("topics_index_other_401", f"/groups/{g}/discussion_topics", "other"),
    ("topic_show_student", f"/groups/{g}/discussion_topics/{s['topic_id']}", "student"),
    ("topic_show_entry", f"/groups/{g}/discussion_topics/{s['topic_id']}?entry_id={s['entry_id']}", "student"),
    ("topic_edit_own_student", f"/groups/{g}/discussion_topics/{s['topic_id']}/edit", "student"),
    ("topic_show_teacher", f"/groups/{g}/discussion_topics/{s['topic_id']}", "teacher"),
    ("topic_show_locked", f"/groups/{g}/discussion_topics/{s['locked_id']}", "student"),
    ("topic_show_ann", f"/groups/{g}/discussion_topics/{s['ann_id']}", "student"),
    ("topic_show_child", f"/groups/{g}/discussion_topics/{s['child_id']}", "student"),
    ("topic_show_other_401", f"/groups/{g}/discussion_topics/{s['topic_id']}", "other"),
    ("topic_new_student", f"/groups/{g}/discussion_topics/new", "student"),
    ("topic_new_ann_student", f"/groups/{g}/discussion_topics/new?is_announcement=true", "student"),
    ("topic_new_teacher", f"/groups/{g}/discussion_topics/new", "teacher"),
    ("topic_new_other_401", f"/groups/{g}/discussion_topics/new", "other"),
    ("topic_edit_student", f"/groups/{g}/discussion_topics/{s['topic_id']}/edit", "student"),
    ("topic_edit_teacher", f"/groups/{g}/discussion_topics/{s['ann_id']}/edit", "teacher"),
    ("pages_index_student", f"/groups/{g}/pages", "student"),
    ("pages_index_teacher", f"/groups/{g}/pages", "teacher"),
    ("pages_index_other_401", f"/groups/{g}/pages", "other"),
    ("page_show_student", f"/groups/{g}/pages/group-page", "student"),
    ("page_show_teacher", f"/groups/{g}/pages/group-page", "teacher"),
    ("page_show_missing", f"/groups/{g}/pages/nope", "student"),
    ("page_edit_student", f"/groups/{g}/pages/group-page/edit", "student"),
    ("page_edit_teacher", f"/groups/{g}/pages/group-page/edit", "teacher"),
    ("course_index_teacher", f"/courses/{s['course_id']}/discussion_topics", "teacher"),
    ("course_index_student", f"/courses/{s['course_id']}/discussion_topics", "other"),
    ("course_ann_teacher", f"/courses/{s['course_id']}/announcements", "teacher"),
    ("course_topic_edit_teacher", f"/courses/{s['course_id']}/discussion_topics/{s['sec_topic_id']}/edit", "teacher"),
    ("cr_graded_edit_teacher", f"/courses/{s['cr_course_id']}/discussion_topics/{s['cr_topic_id']}/edit", "teacher"),
    ("course_sec_topic_teacher", f"/courses/{s['course_id']}/discussion_topics/{s['sec_topic_id']}", "teacher"),
    ("course_sec_topic_visible", f"/courses/{s['course_id']}/discussion_topics/{s['sec_topic_id']}", "other"),
    ("course_sec_topic_hidden", f"/courses/{s['course_id']}/discussion_topics/{s['sec_topic_id']}", "student"),
    ("topic_edit_other_401", f"/groups/{g}/discussion_topics/{s['topic_id']}/edit", "other"),
    ("course_page_hidden_401", f"/courses/{s['course_id']}/pages/{s['hidden_url']}", "student"),
    ("course_page_hidden_by_id_401", f"/courses/{s['course_id']}/pages/{s['hidden_id']}", "student"),
    ("course_page_hidden_teacher", f"/courses/{s['course_id']}/pages/{s['hidden_url']}", "teacher"),
]
ONLY = sys.argv[4:]
if ONLY:
    CASES = [c for c in CASES if any(c[0].startswith(o) for o in ONLY)]

ok = 0
for name, path, who in CASES:
    ra = get(rails, path, who)
    rb = get(rust, path, who)
    diffs = []
    if ra[0] != rb[0]:
        diffs.append(f"status {ra[0]} != {rb[0]}")
    if ra[1] != rb[1]:
        diffs.append(f"headers {ra[1]} != {rb[1]}")
    ea, eb = extract_env(ra[2]), extract_env(rb[2])
    if ea != eb:
        ka, kb = set(ea or {}), set(eb or {})
        only_a = sorted(ka - kb)
        only_b = sorted(kb - ka)
        val_diffs = [k for k in sorted(ka & kb) if ea[k] != eb[k]]
        diffs.append(f"ENV only_rails={only_a} only_rust={only_b} val_diffs={val_diffs}")
        for k in val_diffs[:12]:
            diffs.append(f"  {k}: rails={ea[k]!r} vs rust={eb[k]!r}")
    if ra[0] == 401:
        if extract_title(ra[2]) != extract_title(rb[2]):
            diffs.append(f"title {extract_title(ra[2])!r} != {extract_title(rb[2])!r}")
        if extract_body_tag(ra[2]) != extract_body_tag(rb[2]):
            diffs.append(f"body_tag {extract_body_tag(ra[2])!r} != {extract_body_tag(rb[2])!r}")
        if extract_unauth_div(ra[2]) != extract_unauth_div(rb[2]):
            diffs.append(f"unauth_div {extract_unauth_div(ra[2])!r} != {extract_unauth_div(rb[2])!r}")
    else:
        na, nb = norm_html(ra[2]), norm_html(rb[2])
        if na != nb:
            diff_lines = list(difflib.unified_diff(na.splitlines(), nb.splitlines(), lineterm="", n=1))[:40]
            diffs.append("HTML diff:\n" + "\n".join(diff_lines))
    same = not diffs
    ok += bool(same)
    print("SAME" if same else "DIFF", name, ra[0], rb[0], "; ".join(diffs))

print(f"{ok} of {len(CASES)} identical")
sys.exit(0 if ok == len(CASES) else 1)
