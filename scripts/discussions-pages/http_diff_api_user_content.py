#!/usr/bin/env python3
"""Gate 1 for api_user_content HTML/URL/media rewriting on wiki pages (API + HTML)."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]
p = s["pages"]
HEADERS = ["content-type", "cache-control", "pragma"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def get(base, path, who, accept):
    h = {
        "Host": "www.example.com",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who])
    try:
        r = OPENER.open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k: r.headers.get(k) for k in HEADERS}, r.read().decode("utf-8", "replace")


def extract_wiki_page_body(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    return (env.get("WIKI_PAGE") or {}).get("body")


CASES = [
    ("api_file_links_teacher", f"/api/v1/courses/{c}/pages/{p['file_links']}", "teacher", "application/json"),
    ("api_video_link_teacher", f"/api/v1/courses/{c}/pages/{p['video_link']}", "teacher", "application/json"),
    ("api_video_link_student", f"/api/v1/courses/{c}/pages/{p['video_link']}", "student", "application/json"),
    ("api_img_file_teacher", f"/api/v1/courses/{c}/pages/{p['img_file']}", "teacher", "application/json"),
    ("api_csp_iframe_teacher", f"/api/v1/courses/{c}/pages/{p['csp_iframe']}", "teacher", "application/json"),
    ("api_yt_malformed_teacher", f"/api/v1/courses/{c}/pages/{p['yt_malformed']}", "teacher", "application/json"),
    ("api_table_link_teacher", f"/api/v1/courses/{c}/pages/{p['table_link']}", "teacher", "application/json"),
    ("api_outsider_refused", f"/api/v1/courses/{c}/pages/{p['file_links']}", "outsider", "application/json"),
    ("html_file_links_teacher", f"/courses/{c}/pages/{p['file_links']}", "teacher", "text/html"),
    ("html_video_link_teacher", f"/courses/{c}/pages/{p['video_link']}", "teacher", "text/html"),
    ("html_img_file_edit_teacher", f"/courses/{c}/pages/{p['img_file']}/edit", "teacher", "text/html"),
    ("html_csp_iframe_teacher", f"/courses/{c}/pages/{p['csp_iframe']}", "teacher", "text/html"),
    ("html_yt_malformed_student", f"/courses/{c}/pages/{p['yt_malformed']}", "student", "text/html"),
    ("html_table_link_edit_teacher", f"/courses/{c}/pages/{p['table_link']}/edit", "teacher", "text/html"),
]

ok = 0
for name, path, who, accept in CASES:
    ra = get(rails, path, who, accept)
    rb = get(rust, path, who, accept)
    diffs = []
    if ra[0] != rb[0]:
        diffs.append(f"status {ra[0]} != {rb[0]}")
    if ra[1] != rb[1]:
        diffs.append(f"headers {ra[1]} != {rb[1]}")
    if accept == "application/json":
        ja, jb = json.loads(ra[2]), json.loads(rb[2])
        if ja != jb:
            diffs.append(f"json body_rails={ja.get('body')!r} body_rust={jb.get('body')!r}")
    else:
        ba, bb = extract_wiki_page_body(ra[2]), extract_wiki_page_body(rb[2])
        if ba != bb:
            diffs.append(f"html WIKI_PAGE.body rails={ba!r} rust={bb!r}")
    same = not diffs
    ok += bool(same)
    print("SAME" if same else "DIFF", name, ra[0], rb[0], "; ".join(diffs))

print(f"{ok} of {len(CASES)} identical")
sys.exit(0 if ok == len(CASES) else 1)
