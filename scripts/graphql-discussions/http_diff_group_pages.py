#!/usr/bin/env python3
"""Gate 1 for group wiki pages that do not exist (show redirects, edit form):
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
    (f"{n}_{who}", f"/groups/{g}/pages/{slug}{suffix}", who)
    for n, slug, suffix in [
        ("missing_show", "test_page", ""),
        ("missing_edit", "test_page", "/edit"),
        ("missing_front_edit", "front-page", "/edit"),
        ("missing_caps_show", "Page1", ""),
    ]
    for who in ("student", "teacher", "other", "outsider")
] + [
    (f"course_{n}_{who}", f"/courses/{s['course_id']}/pages/test_page{suffix}", who)
    for n, suffix in [("missing_show", ""), ("missing_edit", "/edit")]
    for who in ("student", "teacher")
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
