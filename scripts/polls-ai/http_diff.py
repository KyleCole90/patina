#!/usr/bin/env python3
"""Sends polls-ai read, HTML, and write requests to the Rails and Rust test servers
on the same DB state and diffs status, headers, body, and (for writes) DB rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON RESTORE_CMD STATE_CMD"""
import json, re, subprocess, sys, urllib.error, urllib.request

rails, rust, setup_path, restore_cmd, state_cmd = sys.argv[1:6]
s = json.load(open(setup_path))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]
HTML_HEADERS = ["content-type", "cache-control", "pragma", "x-canvas-user-id", "content-security-policy"]
FROZEN_NOW = "2026-11-23T16:00:00Z"


def req_once(base, method, path, who, auth_kind="token", body=None, extra=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": FROZEN_NOW,
        "X-Canvas-Test-Time-Frozen": "1",
    }
    if who:
        if auth_kind == "token":
            h["Authorization"] = "Bearer " + s[who]["token"]
        else:
            h["X-Canvas-Test-Pseudonym"] = str(s[who]["pseudonym"])
    if extra:
        h.update(extra)
    data = None
    if body is not None:
        if isinstance(body, dict):
            data = json.dumps(body).encode()
            h.setdefault("Content-Type", "application/json")
        else:
            data = body.encode()
            h.setdefault("Content-Type", "application/x-www-form-urlencoded")
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        resp = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()


def normalize_groupby_keys(v):
    """Rails `group(:poll_choice_id).count` has no ORDER BY, so Postgres returns
    hash-agg key order for `total_results` and `results`. Normalize only those maps."""
    if isinstance(v, dict):
        out = {}
        for k, val in v.items():
            if k in ("total_results", "results") and isinstance(val, dict):
                out[k] = {sk: val[sk] for sk in sorted(val.keys())}
            else:
                out[k] = normalize_groupby_keys(val)
        return out
    if isinstance(v, list):
        return [normalize_groupby_keys(x) for x in v]
    return v


def diff_json_pair(a, b):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
    except ValueError:
        ja, jb = a[2], b[2]
    if ja != jb:
        problems.append(f"body differs:\n  rails: {a[2][:500]!r}\n  rust:  {b[2][:500]!r}")
    elif a[2] != b[2]:
        na = json.dumps(normalize_groupby_keys(ja), separators=(",", ":"), ensure_ascii=False)
        nb = json.dumps(normalize_groupby_keys(jb), separators=(",", ":"), ensure_ascii=False)
        if na != nb:
            problems.append(f"body bytes differ (key order/escaping):\n  rails: {a[2][:500]!r}\n  rust:  {b[2][:500]!r}")
    return problems


def extract_env(html_bytes):
    m = re.search(rb"ENV = (\{.*?\});\n", html_bytes, re.S)
    if not m:
        return None
    return json.loads(m.group(1).decode("utf-8"))


def diff_html_pair(a, b):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HTML_HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    ea, eb = extract_env(a[2]), extract_env(b[2])
    if ea is None or eb is None:
        if a[2] != b[2]:
            problems.append(f"non-ENV html differs (len rails={len(a[2])} rust={len(b[2])})")
    else:
        if ea != eb:
            ka, kb = set(ea.keys()), set(eb.keys())
            if ka != kb:
                problems.append(f"ENV keys differ: only_rails={sorted(ka-kb)} only_rust={sorted(kb-ka)}")
            for k in sorted(ka & kb):
                if ea[k] != eb[k]:
                    problems.append(f"ENV[{k!r}] differs: rails={ea[k]!r} rust={eb[k]!r}")
        # Check key structural markers: title, body class, bundles, content div, crumbs
        for pat, name in [
            (rb"<title>(.*?)</title>", "title"),
            (rb'<body class="([^"]*)"', "body_class"),
            (rb'<div id="content"[^>]*>(.*?)</div>', "content"),
            (rb'<div id="keyboard_navigation">', "keyboard_nav"),
            (rb"window\.bundles = \[\]\)\.push\('([^']+)'\)", "bundles"),
        ]:
            ma = re.findall(pat, a[2], re.S)
            mb = re.findall(pat, b[2], re.S)
            if ma != mb:
                problems.append(f"HTML {name} differs: rails={ma!r} rust={mb!r}")
    return problems


# ---------------------------------------------------------------------------
# 1. JSON Read cases
# ---------------------------------------------------------------------------
JSON_ACCEPT = {"Accept": "application/json"}
XHR_ACCEPT = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}
JSONAPI_ACCEPT = {"Accept": "application/vnd.api+json"}
STR_IDS = {"Accept": "application/json+canvas-string-ids"}

read_cases = []

# Polls
for who in ["teacher", "student", "site_admin", "outsider", None]:
    for extra in [None, JSONAPI_ACCEPT, STR_IDS]:
        read_cases.append(("GET", "/api/v1/polls", who, "token", extra))
        read_cases.append(("GET", "/api/v1/polls?per_page=2&page=1", who, "token", extra))
    for pk in ["poll1", "poll2", "poll3"]:
        read_cases.append(("GET", f"/api/v1/polls/{s[pk]}", who, "token", None))
    read_cases.append(("GET", "/api/v1/polls/999999", who, "token", None))

# Poll Choices
for who in ["teacher", "student", "other_teacher", None]:
    for pk in ["poll1", "poll2", "poll3"]:
        read_cases.append(("GET", f"/api/v1/polls/{s[pk]}/poll_choices", who, "token", None))
    read_cases.append(("GET", f"/api/v1/polls/{s['poll1']}/poll_choices", who, "token", JSONAPI_ACCEPT))
    read_cases.append(("GET", f"/api/v1/polls/{s['poll1']}/poll_choices/{s['c2']}", who, "token", None))
    read_cases.append(("GET", f"/api/v1/polls/{s['poll2']}/poll_choices/{s['p2_c1']}", who, "token", None))
    read_cases.append(("GET", f"/api/v1/polls/{s['poll3']}/poll_choices/{s['p3_c1']}", who, "token", None))

# Poll Sessions
for who in ["teacher", "student", "student2", "other_teacher", None]:
    read_cases.append(("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions", who, "token", None))
    read_cases.append(("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions", who, "token", JSONAPI_ACCEPT))
    for sk in ["s_open_pub", "s_open_priv", "s_closed_sub", "s_other_sec"]:
        read_cases.append(("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s[sk]}", who, "token", None))
    for ep in ["opened", "closed"]:
        read_cases.append(("GET", f"/api/v1/poll_sessions/{ep}", who, "token", None))
        read_cases.append(("GET", f"/api/v1/poll_sessions/{ep}", who, "token", JSONAPI_ACCEPT))

# Poll Submissions
for who in ["teacher", "student", "student2", None]:
    read_cases.append(("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_closed_sub']}/poll_submissions/{s['sub_closed']}", who, "token", None))
    read_cases.append(("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_pub']}/poll_submissions/{s['sub_pub']}", who, "token", None))

# AI Experiences JSON (API + Web JSON + XHR)
for who in ["teacher", "student", "outsider", None]:
    for extra in [None, STR_IDS]:
        read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/ai_experiences", who, "token", extra))
        read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/ai_experiences?workflow_state=published", who, "token", extra))
        read_cases.append(("GET", f"/api/v1/courses/{s['disabled_course']}/ai_experiences", who, "token", extra))
        read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_pub']}", who, "token", extra))
        read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_unpub']}", who, "token", extra))
        read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_del']}", who, "token", extra))
    for hdr in [JSON_ACCEPT, XHR_ACCEPT]:
        read_cases.append(("GET", f"/courses/{s['course1']}/ai_experiences", who, "session", hdr))
        read_cases.append(("GET", f"/courses/{s['course1']}/ai_experiences/{s['exp_pub']}", who, "session", hdr))
        read_cases.append(("GET", f"/courses/{s['course1']}/ai_experiences/{s['exp_unpub']}", who, "session", hdr))

# AI Conversations active_conversation
for who in ["teacher", "student", "outsider", None]:
    read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_pub']}/conversations", who, "token", None))
    read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_pub_with_conv']}/conversations", who, "token", None))

# SmartSearch
for who in ["teacher", "student", "outsider", None]:
    read_cases.append(("GET", f"/api/v1/courses/{s['course1']}/smartsearch", who, "token", None))
    read_cases.append(("GET", f"/api/v1/courses/{s['smart_course']}/smartsearch", who, "token", None))
    read_cases.append(("GET", f"/api/v1/courses/{s['smart_course']}/smartsearch?q=foo", who, "token", None))
    read_cases.append(("GET", "/api/v1/courses/999999/smartsearch", who, "token", None))

read_same = read_diffs = 0
for method, path, who, auth_kind, extra in read_cases:
    a = req_once(rails, method, path, who, auth_kind, None, extra)
    b = req_once(rust, method, path, who, auth_kind, None, extra)
    probs = diff_json_pair(a, b)
    if "etag" in b[1]:
        c = req_once(rust, method, path, who, auth_kind, None, {**(extra or {}), "If-None-Match": b[1]["etag"]})
        if c[0] != 304:
            probs.append(f"rust If-None-Match gave {c[0]}")
    if probs:
        read_diffs += 1
        print(f"READ DIFF {who} {auth_kind} {method} {path} {extra}:\n  " + "\n  ".join(probs))
    else:
        read_same += 1

# ---------------------------------------------------------------------------
# 2. HTML Page Read cases
# ---------------------------------------------------------------------------
HTML_ACCEPT = {"Accept": "text/html,application/xhtml+xml"}
html_cases = [
    ("GET", f"/courses/{s['course1']}/ai_experiences", "teacher"),
    ("GET", f"/courses/{s['course1']}/ai_experiences", "student"),
    ("GET", f"/courses/{s['disabled_course']}/ai_experiences", "teacher"),
    ("GET", f"/courses/{s['course1']}/ai_experiences/{s['exp_pub']}", "teacher"),
    ("GET", f"/courses/{s['course1']}/ai_experiences/{s['exp_pub']}", "student"),
    ("GET", f"/courses/{s['course1']}/ai_experiences/new", "teacher"),
    ("GET", f"/courses/{s['course1']}/ai_experiences/new", "student"),
    ("GET", f"/courses/{s['course1']}/ai_experiences/{s['exp_pub']}/edit", "teacher"),
    ("GET", f"/courses/{s['course1']}/ai_experiences/{s['exp_pub']}/edit", "student"),
]
html_same = html_diffs = 0
for method, path, who in html_cases:
    # Warm badge count on rails first so both see the same badge_count row
    req_once(rails, method, path, who, "session", None, HTML_ACCEPT)
    a = req_once(rails, method, path, who, "session", None, HTML_ACCEPT)
    b = req_once(rust, method, path, who, "session", None, HTML_ACCEPT)
    probs = diff_html_pair(a, b)
    if probs:
        html_diffs += 1
        print(f"HTML DIFF {who} {method} {path}:\n  " + "\n  ".join(probs))
    else:
        html_same += 1

# ---------------------------------------------------------------------------
# 3. Write cases (with DB snapshot restore and row state diff)
# ---------------------------------------------------------------------------
write_cases = [
    # Polls
    ("POST", "/api/v1/polls", "teacher", "token", {"polls": [{"question": "New Poll", "description": "New Desc"}]}, None),
    ("POST", "/api/v1/polls", "student", "token", {"polls": [{"question": "Forbidden Poll"}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}", "teacher", "token", {"polls": [{"question": "Updated Question"}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}", "student", "token", {"polls": [{"question": "Nope"}]}, None),
    ("DELETE", f"/api/v1/polls/{s['poll1']}", "teacher", "token", None, None),
    ("DELETE", f"/api/v1/polls/{s['poll1']}", "student", "token", None, None),
    # Poll Choices
    ("POST", f"/api/v1/polls/{s['poll1']}/poll_choices", "teacher", "token", {"poll_choices": [{"text": "Choice D", "is_correct": False, "position": 4}]}, None),
    ("POST", f"/api/v1/polls/{s['poll1']}/poll_choices", "teacher", "token", {"poll_choices": [{"text": "Blank Correct", "is_correct": "", "position": 5}]}, None),
    ("POST", f"/api/v1/polls/{s['poll1']}/poll_choices", "student", "token", {"poll_choices": [{"text": "Nope"}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}/poll_choices/{s['c2']}", "teacher", "token", {"poll_choices": [{"text": "Renamed Choice"}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}/poll_choices/{s['c2']}", "teacher", "token", {"poll_choices": [{"is_correct": ""}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}/poll_choices/{s['c2']}", "student", "token", {"poll_choices": [{"text": "Nope"}]}, None),
    ("DELETE", f"/api/v1/polls/{s['poll1']}/poll_choices/{s['c3']}", "teacher", "token", None, None),
    ("DELETE", f"/api/v1/polls/{s['poll1']}/poll_choices/{s['c3']}", "student", "token", None, None),
    # Poll Sessions
    ("POST", f"/api/v1/polls/{s['poll3']}/poll_sessions", "teacher", "token", {"poll_sessions": [{"course_id": s["course1"], "course_section_id": s["section1a"], "has_public_results": True}]}, None),
    ("POST", f"/api/v1/polls/{s['poll3']}/poll_sessions", "teacher", "token", {"poll_sessions": [{"course_id": s["course1"], "course_section_id": s["section1a"], "has_public_results": ""}]}, None),
    ("POST", f"/api/v1/polls/{s['poll3']}/poll_sessions", "teacher", "token", {"poll_sessions": [{"course_id": s["course1"], "course_section_id": s["section1a"] + 666}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_priv']}", "teacher", "token", {"poll_sessions": [{"course_section_id": s["section1b"], "has_public_results": True}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_priv']}", "teacher", "token", {"poll_sessions": [{"course_id": s["course2"], "course_section_id": s["section2a"]}]}, None),
    ("PUT", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_priv']}", "student", "token", {"poll_sessions": [{"course_section_id": s["section1b"]}]}, None),
    ("DELETE", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_priv']}", "teacher", "token", None, None),
    ("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_closed_sub']}/open", "teacher", "token", None, None),
    ("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_closed_sub']}/open", "other_teacher", "token", None, None),
    ("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_closed_sub']}/open", "student", "token", None, None),
    ("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_pub']}/close", "teacher", "token", None, None),
    ("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_pub']}/close", "other_teacher", "token", None, None),
    ("GET", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_pub']}/close", "student", "token", None, None),
    # Poll Submissions
    ("POST", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_priv']}/poll_submissions", "student", "token", {"poll_submissions": [{"poll_choice_id": s["c2"]}]}, None),
    ("POST", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_open_priv']}/poll_submissions", "student", "token", {"poll_submissions": [{"filler": True}]}, None),
    ("POST", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_other_sec']}/poll_submissions", "student", "token", {"poll_submissions": [{"poll_choice_id": s["c2"]}]}, None),
    ("POST", f"/api/v1/polls/{s['poll1']}/poll_sessions/{s['s_closed_sub']}/poll_submissions", "student2", "token", {"poll_submissions": [{"poll_choice_id": s["c2"]}]}, None),
    # AI Experiences writes
    ("POST", f"/courses/{s['course1']}/ai_experiences", "teacher", "session", {"ai_experience": {"title": "Created Exp", "description": "Desc", "facts": "Facts", "learning_objective": "Obj", "pedagogical_guidance": "Guide", "context_file_ids": []}}, XHR_ACCEPT),
    ("POST", f"/courses/{s['course1']}/ai_experiences", "teacher", "session", {"ai_experience": {"title": "", "learning_objective": "Obj", "pedagogical_guidance": "Guide"}}, XHR_ACCEPT),
    ("POST", f"/courses/{s['course1']}/ai_experiences", "student", "session", {"ai_experience": {"title": "Nope", "learning_objective": "Obj", "pedagogical_guidance": "Guide"}}, XHR_ACCEPT),
    ("PUT", f"/courses/{s['course1']}/ai_experiences/{s['exp_unpub']}", "teacher", "session", {"ai_experience": {"title": "Edited Title", "description": "Edited Desc", "workflow_state": "published", "context_file_ids": []}}, XHR_ACCEPT),
    ("PUT", f"/courses/{s['course1']}/ai_experiences/{s['exp_pub_with_conv']}", "teacher", "session", {"ai_experience": {"workflow_state": "unpublished"}}, XHR_ACCEPT),
    ("PUT", f"/courses/{s['course1']}/ai_experiences/{s['exp_unpub']}", "student", "session", {"ai_experience": {"title": "Nope"}}, XHR_ACCEPT),
    ("DELETE", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_unpub']}", "teacher", "token", None, None),
    ("DELETE", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_unpub']}", "student", "token", None, None),
    # AI Conversations create (503 + completes existing active conv)
    ("POST", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_pub']}/conversations", "student", "token", {}, None),
    ("POST", f"/api/v1/courses/{s['course1']}/ai_experiences/{s['exp_pub_with_conv']}/conversations", "student", "token", {}, None),
]

write_same = write_diffs = 0
for method, path, who, auth_kind, body, extra in write_cases:
    subprocess.run(restore_cmd, shell=True, check=True)
    a = req_once(rails, method, path, who, auth_kind, body, extra)
    state_a = subprocess.check_output(state_cmd, shell=True, text=True)

    subprocess.run(restore_cmd, shell=True, check=True)
    b = req_once(rust, method, path, who, auth_kind, body, extra)
    state_b = subprocess.check_output(state_cmd, shell=True, text=True)

    probs = diff_json_pair(a, b)
    if state_a != state_b:
        probs.append(f"DB state differs:\n  rails:\n{state_a}\n  rust:\n{state_b}")
    if probs:
        write_diffs += 1
        print(f"WRITE DIFF {who} {method} {path}:\n  " + "\n  ".join(probs))
    else:
        write_same += 1

subprocess.run(restore_cmd, shell=True, check=True)
print(
    f"reads: {read_same}/{read_same + read_diffs} identical; "
    f"html: {html_same}/{html_same + html_diffs} identical; "
    f"writes: {write_same}/{write_same + write_diffs} identical"
)
sys.exit(1 if (read_diffs or html_diffs or write_diffs) else 0)
