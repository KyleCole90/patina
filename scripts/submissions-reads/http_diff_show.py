#!/usr/bin/env python3
"""Gate 1 HTTP parity for submissions#show, anonymous_submissions#show, and submissions/downloads#show.
Usage: http_diff_show.py RAILS_URL RUST_URL SETUP_JSON DB"""
import json, re, subprocess, sys, urllib.request, urllib.error

RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]

class NoRedir(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None

OP = urllib.request.build_opener(NoRedir())

def reset_read_state(user_id):
    subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc",
         f"DELETE FROM content_participations WHERE user_id = {user_id};"],
        check=True, capture_output=True
    )

def fetch(base, path, pseudonym):
    h = {
        "Host": "www.example.com",
        "Accept": "text/html,application/xhtml+xml",
        "X-Canvas-Test-Pseudonym": str(pseudonym),
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": "2026-11-26T20:00:00Z",
        "X-Canvas-Test-Time-Frozen": "1",
    }
    try:
        r = OP.open(urllib.request.Request(base + path, headers=h))
        return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read().decode("utf-8", "replace")

def extract_env(html):
    m = re.search(r"^\s*ENV\s*=\s*(\{.*\});\s*$", html, re.MULTILINE)
    return json.loads(m.group(1)) if m else None

def extract_content(html):
    m = re.search(r'<div id="content"[^>]*>(.*?)</div>\s*</div>\s*<div id="right-side-wrapper"', html, re.DOTALL)
    return m.group(1) if m else ""

def extract_crumbs(html):
    m = re.search(r'<nav id="breadcrumbs"[^>]*>(.*?)</nav>', html, re.DOTALL)
    if not m:
        return ""
    s = re.sub(r"\s+", " ", m.group(1)).strip()
    return s.replace("&#x2f;", "/")

def norm_html(s):
    s = re.sub(r'preview=1&amp;rand=\d+', 'preview=1&amp;rand=<RAND>', s)
    return re.sub(r"\s+", " ", s).strip()

def first_diff(a, b, path="$"):
    if type(a) != type(b):
        return f"{path}: type {type(a).__name__}({a!r}) != {type(b).__name__}({b!r})"
    if isinstance(a, dict):
        ka, kb = set(a.keys()), set(b.keys())
        if ka != kb:
            return f"{path}: keys only_rails={sorted(ka - kb)} only_rust={sorted(kb - ka)}"
        for k in sorted(ka):
            d = first_diff(a[k], b[k], f"{path}.{k}")
            if d:
                return d
        return ""
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: len rails={len(a)} != rust={len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_diff(x, y, f"{path}[{i}]")
            if d:
                return d
        return ""
    if a != b:
        return f"{path}: rails={a!r} != rust={b!r}"
    return ""

c = S["course"]
s1 = S["s1"]["id"]
cases = [
    # HTML submissions#show
    ("teacher plain (rubric+comments+attempts+omit)", f"/courses/{c}/assignments/{S['asg_plain']}/submissions/{s1}", "teacher", 200, False, ()),
    ("student plain (self+mark_read)", f"/courses/{c}/assignments/{S['asg_plain']}/submissions/{s1}", "s1", 200, True, ()),
    ("observer plain", f"/courses/{c}/assignments/{S['asg_plain']}/submissions/{s1}", "obs", 200, False, ()),
    ("teacher muted (unposted)", f"/courses/{c}/assignments/{S['asg_muted']}/submissions/{s1}", "teacher", 200, False, ()),
    ("student muted (grade hidden)", f"/courses/{c}/assignments/{S['asg_muted']}/submissions/{s1}", "s1", 200, True, ("90%",)),
    ("peer reviewer non-anon", f"/courses/{c}/assignments/{S['asg_pr']}/submissions/{s1}", "s2", 200, False, ()),
    ("peer reviewer anon_submissions", f"/courses/{c}/assignments/{S['asg_anon_pr']}/anonymous_submissions/{S['anon_pr_id']}", "s2", 200, False, ("Sam", str(s1))),
    ("peer reviewer anon on non-anon URL refused", f"/courses/{c}/assignments/{S['asg_anon_pr']}/submissions/{s1}", "s2", 401, False, ()),
    ("teacher anon_grading refused", f"/courses/{c}/assignments/{S['asg_anon_grade']}/submissions/{s1}", "teacher", 401, False, ()),
    ("student anon_grading self allowed", f"/courses/{c}/assignments/{S['asg_anon_grade']}/submissions/{s1}", "s1", 200, True, ()),
    ("teacher excused", f"/courses/{c}/assignments/{S['asg_exc']}/submissions/{s1}", "teacher", 200, False, ()),
    ("student excused", f"/courses/{c}/assignments/{S['asg_exc']}/submissions/{s1}", "s1", 200, True, ()),
    ("section-limited TA allowed by course manage_grades", f"/courses/{c}/assignments/{S['asg_plain']}/submissions/{s1}", "ta", 200, False, ()),
    ("other student refused", f"/courses/{c}/assignments/{S['asg_plain']}/submissions/{s1}", "s2", 401, False, ()),
    ("outsider refused", f"/courses/{c}/assignments/{S['asg_plain']}/submissions/{s1}", "out", 401, False, ()),
    # Downloads (?download=...)
    ("download sub attachment inline", f"/courses/{c}/assignments/{S['asg_upload']}/submissions/{s1}?download={S['sub_att_id']}&inline=1", "teacher", 302, False, ()),
    ("download sub attachment frd", f"/courses/{c}/assignments/{S['asg_upload']}/submissions/{s1}?download={S['sub_att_id']}", "s1", 302, False, ()),
    ("download comment attachment", f"/courses/{c}/assignments/{S['asg_plain']}/submissions/{s1}?comment_id={S['c1_id']}&download={S['c_att_id']}", "teacher", 302, False, ()),
    ("download outsider refused", f"/courses/{c}/assignments/{S['asg_upload']}/submissions/{s1}?download={S['sub_att_id']}", "out", 401, False, ()),
]

passed = 0
for name, path, role, exp_st, reset_rs, forbid in cases:
    p = S[role]["p"]
    if reset_rs:
        reset_read_state(S[role]["id"])
    st_r, h_r, b_r = fetch(RAILS, path, p)
    if reset_rs:
        reset_read_state(S[role]["id"])
    st_u, h_u, b_u = fetch(RUST, path, p)

    err = ""
    if st_r != exp_st or st_u != exp_st:
        err = f"status exp={exp_st} rails={st_r} rust={st_u}"
    elif st_r == 302:
        if h_r.get("location") != h_u.get("location"):
            err = f"location rails={h_r.get('location')!r} rust={h_u.get('location')!r}"
    elif st_r == 200:
        for bad in forbid:
            if bad and bad in b_u:
                err = f"LEAK: found {bad!r} in rust HTML"
                break
        if not err:
            er, eu = extract_env(b_r), extract_env(b_u)
            if er is None or eu is None:
                err = f"missing ENV rails={er is not None} rust={eu is not None}"
            else:
                err = first_diff(er, eu, "$ENV")
        if not err:
            for pat, lbl in [(r"<title>(.*?)</title>", "title"), (r'<body class="([^"]*)"', "body_class")]:
                mr, mu = re.search(pat, b_r), re.search(pat, b_u)
                vr, vu = (mr.group(1).strip() if mr else None), (mu.group(1).strip() if mu else None)
                if vr != vu:
                    err = f"{lbl}: rails={vr!r} != rust={vu!r}"
                    break
        if not err:
            cr_b, cu_b = extract_crumbs(b_r), extract_crumbs(b_u)
            if cr_b != cu_b:
                err = f"crumbs: rails={cr_b!r} != rust={cu_b!r}"
        if not err:
            cr, cu = norm_html(extract_content(b_r)), norm_html(extract_content(b_u))
            if cr != cu:
                i = 0
                while i < min(len(cr), len(cu)) and cr[i] == cu[i]:
                    i += 1
                err = f"#content diff at {i}: rails={cr[max(0,i-40):i+80]!r} vs rust={cu[max(0,i-40):i+80]!r}"

    if not err:
        passed += 1
        print(f"  PASS  {name}")
    else:
        print(f"  FAIL  {name}: {err[:400]}")

print(f"{passed} of {len(cases)} identical")
sys.exit(0 if passed == len(cases) else 1)
