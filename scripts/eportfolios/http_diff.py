#!/usr/bin/env python3
"""Sends eportfolios read and write requests to the Rails and Rust test servers
on the same DB state and diffs status, headers, body, and (for writes) DB rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON RESTORE_CMD STATE_CMD"""
import json, subprocess, sys, urllib.error, urllib.request

rails, rust, setup_path, restore_cmd, state_cmd = sys.argv[1:6]
s = json.load(open(setup_path))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]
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


def diff_pair(label, a, b, allow_key_order=False):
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
        problems.append(f"body differs:\n  rails: {a[2][:400]!r}\n  rust:  {b[2][:400]!r}")
    elif not allow_key_order and a[2] != b[2]:
        problems.append(f"body bytes differ (key order/escaping):\n  rails: {a[2][:400]!r}\n  rust:  {b[2][:400]!r}")
    return problems


read_cases = []
# API reads across users
for who in ["admin", "owner", "other", None]:
    read_cases.append(("GET", f"/api/v1/users/{s['owner_id']}/eportfolios", who, "token", None))
    read_cases.append(("GET", f"/api/v1/users/{s['owner_id']}/eportfolios?include[]=deleted", who, "token", None))
    read_cases.append(("GET", "/api/v1/users/self/eportfolios?include[]=deleted", who, "token", None))
    for ep_k in ["active_ep", "public_ep", "flagged_ep", "spam_ep", "deleted_ep"]:
        read_cases.append(("GET", f"/api/v1/eportfolios/{s[ep_k]}", who, "token", None))
        read_cases.append(("GET", f"/api/v1/eportfolios/{s[ep_k]}/pages", who, "token", None))
    read_cases.append(("GET", "/api/v1/eportfolios/999999", who, "token", None))
    read_cases.append(("GET", "/api/v1/eportfolios/999999/pages", who, "token", None))

# Web JSON reads (with Accept: application/json, both plain and XHR)
JSON_ACCEPT = {"Accept": "application/json"}
XHR_ACCEPT = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}
for hdr in [JSON_ACCEPT, XHR_ACCEPT]:
    for who in ["admin", "owner", "other", None]:
        for ep_k in ["active_ep", "public_ep", "flagged_ep", "deleted_ep"]:
            read_cases.append(("GET", f"/eportfolios/{s[ep_k]}", who, "session", hdr))
            read_cases.append(("GET", f"/eportfolios/{s[ep_k]}/categories", who, "session", hdr))
            read_cases.append(("GET", f"/eportfolios/{s[ep_k]}/recent_submissions?page=1&per_page=10", who, "session", hdr))
        read_cases.append(("GET", f"/eportfolios/{s['active_ep']}/categories/{s['active_cat']}", who, "session", hdr))
        read_cases.append(("GET", f"/eportfolios/{s['active_ep']}/categories/{s['active_cat']}/pages?page=1&per_page=10", who, "session", hdr))

read_same = read_diffs = 0
for method, path, who, auth_kind, base_extra in read_cases:
    for accept_extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        extra = dict(base_extra or {})
        if accept_extra:
            extra.update(accept_extra)
        a = req_once(rails, method, path, who, auth_kind, None, extra)
        b = req_once(rust, method, path, who, auth_kind, None, extra)
        probs = diff_pair(f"{method} {path}", a, b)
        if "etag" in b[1]:
            c = req_once(rust, method, path, who, auth_kind, None, {**extra, "If-None-Match": b[1]["etag"]})
            if c[0] != 304:
                probs.append(f"rust If-None-Match gave {c[0]}")
        if probs:
            read_diffs += 1
            print(f"READ DIFF {who} {auth_kind} {method} {path} {extra}:\n  " + "\n  ".join(probs))
        else:
            read_same += 1

write_cases = [
    # API writes
    ("DELETE", f"/api/v1/eportfolios/{s['active_ep']}", "admin", "token", None, None),
    ("DELETE", f"/api/v1/eportfolios/{s['active_ep']}", "owner", "token", None, None),
    ("DELETE", f"/api/v1/eportfolios/{s['active_ep']}", "other", "token", None, None),
    ("PUT", f"/api/v1/eportfolios/{s['active_ep']}/moderate?spam_status=marked_as_spam", "admin", "token", None, None),
    ("PUT", f"/api/v1/eportfolios/{s['deleted_ep']}/moderate?spam_status=marked_as_spam", "admin", "token", None, None),
    ("PUT", f"/api/v1/eportfolios/{s['active_ep']}/moderate?spam_status=spam_it_up", "admin", "token", None, None),
    ("PUT", f"/api/v1/eportfolios/{s['active_ep']}/moderate?spam_status=marked_as_spam", "owner", "token", None, None),
    ("PUT", f"/api/v1/users/{s['owner_id']}/eportfolios?spam_status=marked_as_spam", "admin", "token", None, None),
    ("PUT", f"/api/v1/users/{s['owner_id']}/eportfolios?spam_status=bad", "admin", "token", None, None),
    ("PUT", f"/api/v1/users/{s['owner_id']}/eportfolios?spam_status=marked_as_spam", "owner", "token", None, None),
    ("PUT", f"/api/v1/eportfolios/{s['deleted_ep']}/restore", "admin", "token", None, None),
    ("PUT", f"/api/v1/eportfolios/{s['deleted_ep']}/restore", "owner", "token", None, None),
    # Web JSON writes
    ("POST", "/eportfolios?include_redirect=true", "other", "session", "eportfolio[name]=New+Port&eportfolio[public]=true", JSON_ACCEPT),
    ("PUT", f"/eportfolios/{s['active_ep']}?eportfolio%5Bname%5D=Renamed&eportfolio%5Bpublic%5D=true", "owner", "session", None, JSON_ACCEPT),
    ("DELETE", f"/eportfolios/{s['active_ep']}", "owner", "session", None, JSON_ACCEPT),
    ("POST", f"/eportfolios/{s['active_ep']}/categories?eportfolio_category%5Bname%5D=section+%231", "owner", "session", None, JSON_ACCEPT),
    ("PUT", f"/eportfolios/{s['active_ep']}/categories/{s['active_cat']}?eportfolio_category%5Bname%5D=Renamed+Cat", "owner", "session", None, JSON_ACCEPT),
    ("DELETE", f"/eportfolios/{s['active_ep']}/categories/{s['empty_cat']}", "owner", "session", None, JSON_ACCEPT),
    ("POST", f"/eportfolios/{s['active_ep']}/entries?eportfolio_entry%5Bname%5D=page+%231&eportfolio_entry%5Beportfolio_category_id%5D={s['active_cat']}", "owner", "session", None, JSON_ACCEPT),
    ("PATCH", f"/eportfolios/{s['active_ep']}/entries/{s['active_entry1']}", "owner", "session", "eportfolio_entry[name]=Updated+Page&section_count=0", JSON_ACCEPT),
    ("DELETE", f"/eportfolios/{s['active_ep']}/entries/{s['active_entry2']}", "owner", "session", None, JSON_ACCEPT),
]

write_same = write_diffs = 0
for method, path, who, auth_kind, body, extra in write_cases:
    subprocess.run(restore_cmd, shell=True, check=True)
    a = req_once(rails, method, path, who, auth_kind, body, extra)
    state_a = subprocess.check_output(state_cmd, shell=True, text=True)

    subprocess.run(restore_cmd, shell=True, check=True)
    b = req_once(rust, method, path, who, auth_kind, body, extra)
    state_b = subprocess.check_output(state_cmd, shell=True, text=True)

    probs = diff_pair(f"{method} {path}", a, b, allow_key_order=not path.startswith("/api/"))
    if state_a != state_b:
        probs.append(f"DB state differs:\n  rails:\n{state_a}\n  rust:\n{state_b}")
    if probs:
        write_diffs += 1
        print(f"WRITE DIFF {who} {method} {path}:\n  " + "\n  ".join(probs))
    else:
        write_same += 1

# Security parity case: unconfirmed user hitting a missing eportfolio id with require_confirmed_email=true
# Must return 403 unverified (before_action :verified_user_check), NOT 404.
subprocess.run(restore_cmd, shell=True, check=True)
slot = sys.argv[6] if len(sys.argv) > 6 else "8"
enable_req = f"docker exec -i canvas-lms-postgres-1 psql -U postgres -d canvas_test_{slot} -v ON_ERROR_STOP=1 -qAt -c \"UPDATE accounts SET settings = E'---\\n:require_confirmed_email: true\\n' WHERE id = {s['root_id']}\""
disable_req = f"docker exec -i canvas-lms-postgres-1 psql -U postgres -d canvas_test_{slot} -v ON_ERROR_STOP=1 -qAt -c \"UPDATE accounts SET settings = NULL WHERE id = {s['root_id']}\""
subprocess.run(enable_req, shell=True, check=True)
try:
    for path in ["/api/v1/eportfolios/999999", f"/api/v1/users/{s['owner_id']}/eportfolios"]:
        a = req_once(rails, "GET", path, "other", "token")
        b = req_once(rust, "GET", path, "other", "token")
        probs = diff_pair(f"unconfirmed GET {path}", a, b)
        if a[0] != 401:
            probs.append(f"expected 401 unverified from Rails, got {a[0]}")
        if probs:
            read_diffs += 1
            print(f"SEC DIFF GET {path}:\n  " + "\n  ".join(probs))
        else:
            read_same += 1
finally:
    subprocess.run(disable_req, shell=True, check=True)
    subprocess.run(restore_cmd, shell=True, check=True)

print(f"reads: {read_same}/{read_same + read_diffs} identical; writes: {write_same}/{write_same + write_diffs} identical")
sys.exit(1 if (read_diffs or write_diffs) else 0)
