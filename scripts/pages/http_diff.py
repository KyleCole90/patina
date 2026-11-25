#!/usr/bin/env python3
"""Gate 1 (HTTP parity) for route group `pages`.
Sends read and write requests to the Rails and Rust test servers on the same DB
state and diffs status, headers, body, and (for writes) DB rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON RESTORE_CMD STATE_CMD"""
import json, subprocess, sys, urllib.error, urllib.request

rails, rust, setup_path, restore_cmd, state_cmd = sys.argv[1:6]
s = json.load(open(setup_path))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate", "location"]
FROZEN_NOW = "2026-11-23T18:00:00Z"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


opener = urllib.request.build_opener(NoRedirect)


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
        resp = opener.open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()


def diff_pair(label, a, b, is_redirect=False):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    check_hdrs = ["location", "content-type"] if is_redirect else HEADERS
    for h in check_hdrs:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if not is_redirect:
        if ("etag" in a[1]) != ("etag" in b[1]):
            problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
        try:
            ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        except ValueError:
            ja, jb = a[2], b[2]
        if ja != jb:
            problems.append(f"body differs:\n  rails: {a[2][:400]!r}\n  rust:  {b[2][:400]!r}")
        elif a[2] != b[2]:
            problems.append(f"body bytes differ (key order/escaping):\n  rails: {a[2][:400]!r}\n  rust:  {b[2][:400]!r}")
    return problems


cid = s["course_id"]
cid2 = s["course_no_fp_id"]
gid = s["group_id"]

read_cases = []
for who in ["teacher", "student", "outsider", None]:
    # Index variants (course)
    for qs in [
        "",
        "?sort=title&order=asc&per_page=2",
        "?sort=title&order=desc&per_page=2&page=2",
        "?sort=created_at&order=asc",
        "?sort=updated_at&order=desc",
        "?published=true",
        "?published=false",
        "?include[]=body",
        "?search_term=Page",
        "?search_term=a",
    ]:
        read_cases.append(("GET", f"/api/v1/courses/{cid}/pages{qs}", who, "token", False))
    # Show & front_page (course)
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['front_url']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['hidden_url']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['locked_future_url']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['prereq_locked_url']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['seq_first_url']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['seq_locked_url']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/page_id:{s['front_id']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/missing-page", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/front_page", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid2}/front_page", who, "token", False))
    # Revisions (course)
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions?per_page=2&page=1", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions/latest", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions/latest?summary=true", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions/1", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions/99", who, "token", False))
    # Title availability (course + group)
    read_cases.append(("GET", f"/api/v1/courses/{cid}/page_title_availability?title=Front+Page", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/page_title_availability?title=Front+Page&current_page_id={s['front_id']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/page_title_availability?title=Unique+Title", who, "token", False))
    read_cases.append(("GET", f"/api/v1/courses/{cid}/page_title_availability", who, "token", False))
    read_cases.append(("GET", f"/api/v1/groups/{gid}/page_title_availability?title=Group+Page", who, "token", False))
    # Group index, show, revisions
    read_cases.append(("GET", f"/api/v1/groups/{gid}/pages", who, "token", False))
    read_cases.append(("GET", f"/api/v1/groups/{gid}/pages/{s['group_page_url']}", who, "token", False))
    read_cases.append(("GET", f"/api/v1/groups/{gid}/pages/{s['group_page_url']}/revisions", who, "token", False))
    read_cases.append(("GET", f"/api/v1/groups/{gid}/pages/{s['group_page_url']}/revisions/latest", who, "token", False))
    read_cases.append(("GET", f"/api/v1/groups/{gid}/pages/{s['group_page_url']}/revisions/1", who, "token", False))

# HTML redirects (301/302)
redirect_cases = [
    ("GET", f"/courses/{cid}/wiki/{s['front_url']}", "teacher", "session", True),
    ("GET", f"/courses/{cid}/wiki/{s['front_id']}?module_item_id=5", "teacher", "session", True),
    ("GET", f"/courses/{cid2}/wiki", "teacher", "session", True),
    ("GET", f"/courses/{cid}/pages/{s['front_id']}", "teacher", "session", True),
]

read_same = read_diffs = 0
for method, path, who, auth_kind, is_redir in read_cases + redirect_cases:
    accepts = [None] if is_redir else [None, {"Accept": "application/json+canvas-string-ids"}]
    for extra in accepts:
        a = req_once(rails, method, path, who, auth_kind, None, extra)
        b = req_once(rust, method, path, who, auth_kind, None, extra)
        probs = diff_pair(f"{method} {path}", a, b, is_redirect=is_redir)
        if not is_redir and "etag" in b[1]:
            c = req_once(rust, method, path, who, auth_kind, None, {**(extra or {}), "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                probs.append(f"rust If-None-Match gave {c[0]}")
        if probs:
            read_diffs += 1
            print(f"READ DIFF {who} {method} {path} {extra}:\n  " + "\n  ".join(probs))
        else:
            read_same += 1

write_cases = [
    # Create (course + group + error + katakana)
    ("POST", f"/api/v1/courses/{cid}/pages", "teacher", "token", {"wiki_page": {"title": "New Wiki Page!", "body": "hello world", "published": True}}, None, False),
    ("POST", f"/api/v1/courses/{cid}/pages", "teacher", "token", {"wiki_page": {"title": "グループ映画プロジェクトの概要hi", "body": "banana"}}, None, False),
    ("POST", f"/api/v1/courses/{cid}/pages", "teacher", "token", {}, None, False),
    ("POST", f"/api/v1/courses/{cid}/pages", "student", "token", {"wiki_page": {"title": "Nope"}}, None, False),
    ("POST", f"/api/v1/groups/{gid}/pages", "student", "token", {"wiki_page": {"title": "New Group Page", "body": "grp content"}}, None, False),
    # Update (course + group + front_page + student edit + errors)
    ("PUT", f"/api/v1/courses/{cid}/pages/{s['hidden_url']}", "teacher", "token", {"wiki_page": {"title": "Renamed Hidden", "body": "Updated text", "published": True}}, None, False),
    ("PUT", f"/api/v1/courses/{cid}/pages/{s['hidden_url']}", "teacher", "token", {"wiki_page": {"editing_roles": "teachers,chimps"}}, None, False),
    ("PUT", f"/api/v1/courses/{cid}/pages/{s['student_edit_url']}", "student", "token", {"wiki_page": {"body": "Student edited body"}}, None, False),
    ("PUT", f"/api/v1/courses/{cid}/pages/{s['student_edit_url']}", "student", "token", {"wiki_page": {"title": "Unauthorized Rename"}}, None, False),
    ("PUT", f"/api/v1/courses/{cid}/pages/nonexistent-url", "teacher", "token", {"wiki_page": {"body": "Created via PUT"}}, None, False),
    ("PUT", f"/api/v1/courses/{cid2}/front_page", "teacher", "token", {"wiki_page": {"title": "New Front Page!", "body": "Welcome"}}, None, False),
    ("PUT", f"/api/v1/courses/{cid2}/front_page", "teacher", "token", {"wiki_page": {"title": "Draft Front", "published": False}}, None, False),
    ("PUT", f"/api/v1/groups/{gid}/pages/{s['group_page_url']}", "student", "token", {"wiki_page": {"body": "Updated group body"}}, None, False),
    # Destroy (course + front_page error + group)
    ("DELETE", f"/api/v1/courses/{cid}/pages/{s['hidden_url']}", "teacher", "token", None, None, False),
    ("DELETE", f"/api/v1/courses/{cid}/pages/{s['front_url']}", "teacher", "token", None, None, False),
    ("DELETE", f"/api/v1/courses/{cid}/pages/{s['hidden_url']}", "student", "token", None, None, False),
    ("DELETE", f"/api/v1/groups/{gid}/pages/{s['group_page_url']}", "student", "token", None, None, False),
    # Revert (course + group + 404)
    ("POST", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions/1", "teacher", "token", None, None, False),
    ("POST", f"/api/v1/courses/{cid}/pages/{s['rev_url']}/revisions/99", "teacher", "token", None, None, False),
    ("POST", f"/api/v1/groups/{gid}/pages/{s['group_page_url']}/revisions/1", "student", "token", None, None, False),
    # Duplicate
    ("POST", f"/api/v1/courses/{cid}/pages/{s['front_url']}/duplicate.json", "teacher", "token", None, None, False),
    ("POST", f"/api/v1/courses/{cid}/pages/{s['front_url']}/duplicate.json", "student", "token", None, None, False),
    # Accessibility scan
    ("POST", f"/api/v1/courses/{cid}/pages/{s['a11y_url']}/accessibility/scan", "teacher", "token", None, None, False),
    ("POST", f"/api/v1/courses/{cid}/pages/{s['a11y_url']}/accessibility/scan", "student", "token", None, None, False),
    # PageComments (create HTML redirect + destroy JSON)
    ("POST", f"/eportfolios/{s['ep_id']}/entries/{s['ep_entry_id']}/comments", "student", "session", "page_comment[message]=Nice+work", {"Accept": "text/html"}, True),
    ("DELETE", f"/eportfolios/{s['ep_id']}/entries/{s['ep_entry_id']}/comments/{s['ep_comment_id']}", "student", "session", None, {"Accept": "application/json"}, False),
]

write_same = write_diffs = 0
for method, path, who, auth_kind, body, extra, is_redir in write_cases:
    subprocess.run(restore_cmd, shell=True, check=True)
    a = req_once(rails, method, path, who, auth_kind, body, extra)
    state_a = subprocess.check_output(state_cmd, shell=True, text=True)

    subprocess.run(restore_cmd, shell=True, check=True)
    b = req_once(rust, method, path, who, auth_kind, body, extra)
    state_b = subprocess.check_output(state_cmd, shell=True, text=True)

    probs = diff_pair(f"{method} {path}", a, b, is_redirect=is_redir)
    if state_a != state_b:
        probs.append(f"DB state differs:\n  rails:\n{state_a}\n  rust:\n{state_b}")
    if probs:
        write_diffs += 1
        print(f"WRITE DIFF {who} {method} {path}:\n  " + "\n  ".join(probs))
    else:
        write_same += 1

print(f"READS:  {read_same}/{read_same + read_diffs} identical ({read_diffs} diffs)")
print(f"WRITES: {write_same}/{write_same + write_diffs} identical ({write_diffs} diffs)")
sys.exit(1 if (read_diffs or write_diffs) else 0)
