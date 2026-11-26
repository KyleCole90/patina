#!/usr/bin/env python3
"""Gate 1 for blueprint course wiki pages HTML + API master_course_restrictions."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
mc, cc = s["master_id"], s["child_id"]
HEADERS = ["content-type", "cache-control", "pragma", "location"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


OPENER = urllib.request.build_opener(NoRedirect())


def get(base, path, who, accept="text/html", cookie=None):
    h = {
        "Host": "www.example.com",
        "Accept": accept,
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


def extract_env(html):
    m = re.search(r"ENV = (\{.*?\});", html, re.S)
    if not m:
        return None
    env = json.loads(m.group(1))
    if "JWT" in env:
        env["JWT"] = "<JWT>"
    return env


def flash_warning(cookie, who, course_id, slug):
    _, _, body, _ = get(rails, f"/courses/{course_id}/pages/{slug}", who, "text/html", cookie)
    return sorted(set(re.findall(r'You are not allowed to edit the page [^"]+"', body)))


CASES = [
    ("api_master_index_teacher", f"/api/v1/courses/{mc}/pages", "teacher", "application/json"),
    ("api_master_index_student", f"/api/v1/courses/{mc}/pages", "student", "application/json"),
    ("api_master_index_outsider", f"/api/v1/courses/{mc}/pages", "outsider", "application/json"),
    ("api_child_index_teacher", f"/api/v1/courses/{cc}/pages", "teacher", "application/json"),
    ("api_child_index_student", f"/api/v1/courses/{cc}/pages", "student", "application/json"),
    ("html_master_index_teacher", f"/courses/{mc}/pages", "teacher", "text/html"),
    ("html_master_show_locked_teacher", f"/courses/{mc}/pages/{s['m_locked']}", "teacher", "text/html"),
    ("html_master_show_unlocked_teacher", f"/courses/{mc}/pages/{s['m_unlocked']}", "teacher", "text/html"),
    ("html_master_show_student", f"/courses/{mc}/pages/{s['m_locked']}", "student", "text/html"),
    ("html_master_edit_teacher", f"/courses/{mc}/pages/{s['m_locked']}/edit", "teacher", "text/html"),
    ("html_child_index_teacher", f"/courses/{cc}/pages", "teacher", "text/html"),
    ("html_child_show_locked_teacher", f"/courses/{cc}/pages/{s['c_locked']}", "teacher", "text/html"),
    ("html_child_show_local_teacher", f"/courses/{cc}/pages/{s['c_local']}", "teacher", "text/html"),
    ("html_child_edit_unlocked_teacher", f"/courses/{cc}/pages/{s['c_unlocked']}/edit", "teacher", "text/html"),
    ("html_child_edit_locked_redirect_teacher", f"/courses/{cc}/pages/{s['c_locked']}/edit", "teacher", "text/html"),
    ("html_child_edit_student_redirect", f"/courses/{cc}/pages/{s['c_unlocked']}/edit", "student", "text/html"),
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
        if json.loads(ra[2]) != json.loads(rb[2]):
            diffs.append(f"json diff rails={ra[2][:300]} rust={rb[2][:300]}")
    elif ra[0] == 302:
        fa = flash_warning(ra[3], who, cc, s["c_locked"])
        fb = flash_warning(rb[3], who, cc, s["c_locked"])
        if fa != fb:
            diffs.append(f"flash {fa} != {fb}")
    else:
        ea, eb = extract_env(ra[2]), extract_env(rb[2])
        if ea != eb:
            ka, kb = set(ea or {}), set(eb or {})
            only_a, only_b = sorted(ka - kb), sorted(kb - ka)
            val_diffs = [k for k in sorted(ka & kb) if ea[k] != eb[k]]
            diffs.append(f"ENV diff only_rails={only_a} only_rust={only_b} val_diffs={val_diffs}")
    same = not diffs
    ok += bool(same)
    print("SAME" if same else "DIFF", name, ra[0], rb[0], "; ".join(diffs))

print(f"{ok} of {len(CASES)} identical")
sys.exit(0 if ok == len(CASES) else 1)
