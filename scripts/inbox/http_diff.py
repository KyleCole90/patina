#!/usr/bin/env python3
"""Sends inbox read and write requests to the Rails and Rust test servers
on the same DB state and diffs status, headers, body, and (for writes) DB rows.
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON RESTORE_CMD STATE_CMD [SLOT]"""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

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


def normalize_unordered(obj):
    """Rails `message.conversation_message_participants.pluck(:user_id)` has no ORDER BY."""
    if isinstance(obj, list):
        return [normalize_unordered(x) for x in obj]
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k == "participating_user_ids" and isinstance(v, list):
                out[k] = sorted(v, key=str)
            else:
                out[k] = normalize_unordered(v)
        return out
    return obj


def diff_pair(label, a, b, allow_key_order=False, check_headers=True, normalize_p_ids=False):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    if check_headers:
        for h in HEADERS:
            if a[1].get(h) != b[1].get(h):
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
    except ValueError:
        ja, jb = a[2], b[2]
    cmp_a = normalize_unordered(ja) if normalize_p_ids else ja
    cmp_b = normalize_unordered(jb) if normalize_p_ids else jb
    if cmp_a != cmp_b:
        problems.append(f"body differs:\n  rails: {a[2][:600]!r}\n  rust:  {b[2][:600]!r}")
    elif not allow_key_order and not normalize_p_ids and a[2] != b[2]:
        problems.append(f"body bytes differ (key order/escaping):\n  rails: {a[2][:600]!r}\n  rust:  {b[2][:600]!r}")
    elif not allow_key_order and normalize_p_ids:
        sa = json.dumps(cmp_a, separators=(",", ":")).encode()
        sb = json.dumps(cmp_b, separators=(",", ":")).encode()
        if sa != sb:
            problems.append(f"body bytes differ (key order/escaping):\n  rails: {a[2][:600]!r}\n  rust:  {b[2][:600]!r}")
    return problems


def extract_env(html_bytes):
    text = html_bytes.decode("utf-8", errors="replace")
    m = re.search(r"ENV\s*=\s*", text)
    if not m:
        return None
    obj, _ = json.JSONDecoder().raw_decode(text[m.end():])
    return obj


c1 = s["course1"]
c2 = s["course2"]
sec1 = s["sec1"]
g1 = s["group1"]
cp = s["conv_priv"]
cg = s["conv_grp"]
cd = s["conv_del"]
t_id = s["teacher"]["id"]
s1_id = s["student1"]["id"]
s2_id = s["student2"]["id"]
s3_id = s["student3"]["id"]
obs_id = s["observer"]["id"]

# ---------------------------------------------------------------------------
# 1. Read parity cases
# ---------------------------------------------------------------------------
read_cases = [
    # GET /api/v1/conversations
    ("GET", "/api/v1/conversations", "teacher", "token", None),
    ("GET", "/api/v1/conversations", "student1", "token", None),
    ("GET", "/api/v1/conversations", "outsider", "token", None),
    ("GET", "/api/v1/conversations", None, "token", None),
    ("GET", "/api/v1/conversations?scope=unread", "student1", "token", None),
    ("GET", "/api/v1/conversations?scope=starred", "teacher", "token", None),
    ("GET", "/api/v1/conversations?scope=sent", "teacher", "token", None),
    ("GET", "/api/v1/conversations?scope=archived", "student2", "token", None),
    ("GET", f"/api/v1/conversations?filter[]=course_{c1}", "teacher", "token", None),
    ("GET", f"/api/v1/conversations?filter[]=course_{c2}", "teacher", "token", None),
    ("GET", f"/api/v1/conversations?filter[]=user_{s1_id}&filter[]=course_{c1}&filter_mode=and", "teacher", "token", None),
    ("GET", f"/api/v1/conversations?filter[]=user_{s2_id}&filter[]=user_{s3_id}&filter_mode=or", "teacher", "token", None),
    ("GET", "/api/v1/conversations?include_all_conversation_ids=true", "teacher", "token", None),
    ("GET", "/api/v1/conversations?include[]=participant_avatars", "teacher", "token", None),
    ("GET", "/api/v1/conversations?interleave_submissions=true", "teacher", "token", None),
    ("GET", "/api/v1/conversations?per_page=1", "teacher", "token", None),
    ("GET", "/api/v1/conversations?per_page=1&page=2", "teacher", "token", None),

    # GET /api/v1/conversations/:id (with auto_mark_as_read=false for pure reads)
    ("GET", f"/api/v1/conversations/{cp}?auto_mark_as_read=false", "teacher", "token", None),
    ("GET", f"/api/v1/conversations/{cp}?auto_mark_as_read=false", "student1", "token", None),
    ("GET", f"/api/v1/conversations/{s['conv_media']}?auto_mark_as_read=false", "teacher", "token", None),
    ("GET", f"/api/v1/conversations/{s['conv_media']}?auto_mark_as_read=false", "student1", "token", None),
    ("GET", f"/api/v1/conversations/{cg}?auto_mark_as_read=false&include[]=participant_avatars", "teacher", "token", None),
    ("GET", f"/api/v1/conversations/{cg}?auto_mark_as_read=false&filter[]=course_{c1}", "teacher", "token", None),
    ("GET", f"/api/v1/conversations/{cp}?auto_mark_as_read=false", "student3", "token", None),
    ("GET", "/api/v1/conversations/999999", "teacher", "token", None),
    ("GET", f"/api/v1/conversations/{cp}", None, "token", None),

    # GET /api/v1/conversations/deleted
    ("GET", f"/api/v1/conversations/deleted?user_id={s1_id}", "admin", "token", None),
    ("GET", f"/api/v1/conversations/deleted?user_id={s2_id}", "admin", "token", None),
    ("GET", f"/api/v1/conversations/deleted?user_id={s1_id}", "student1", "token", None),
    ("GET", "/api/v1/conversations/deleted", None, "token", None),

    # GET /api/v1/conversations/batches
    ("GET", "/api/v1/conversations/batches", "teacher", "token", None),
    ("GET", "/api/v1/conversations/batches", "student1", "token", None),
    ("GET", "/api/v1/conversations/batches", None, "token", None),

    # GET /api/v1/search/recipients, /search/recipients, /api/v1/conversations/find_recipients
    ("GET", "/api/v1/search/recipients", "teacher", "token", None),
    ("GET", "/api/v1/search/recipients", "student1", "token", None),
    ("GET", "/api/v1/search/recipients", "observer", "token", None),
    ("GET", "/api/v1/search/recipients", "outsider", "token", None),
    ("GET", "/api/v1/search/recipients", "admin", "token", None),
    ("GET", "/api/v1/search/recipients", None, "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}_students", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}_teachers", "student1", "token", None),
    ("GET", f"/api/v1/search/recipients?context=section_{sec1}", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=group_{g1}", "student1", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&type=user", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&type=context", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&search=Bravo", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&search=SIS-S1", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&exclude[]={s1_id}", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&synthetic_contexts=true", "teacher", "token", None),
    ("GET", "/api/v1/search/recipients?permissions[]=send_messages", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?user_id={s1_id}", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&per_page=1", "teacher", "token", None),
    ("GET", f"/api/v1/search/recipients?context=course_{c1}&per_page=-1", "teacher", "token", None),
    ("GET", f"/search/recipients?context=course_{c1}", "teacher", "session", {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}),
    ("GET", f"/api/v1/conversations/find_recipients?context=course_{c1}", "teacher", "token", None),
]

read_same = read_diffs = 0
for method, path, who, auth_kind, base_extra in read_cases:
    for accept_extra in [None, {"Accept": "application/json+canvas-string-ids"}]:
        if base_extra and accept_extra:
            continue
        extra = dict(base_extra or {})
        if accept_extra:
            extra.update(accept_extra)
        a = req_once(rails, method, path, who, auth_kind, None, extra)
        b = req_once(rust, method, path, who, auth_kind, None, extra)
        probs = diff_pair(f"{method} {path}", a, b)
        if probs:
            read_diffs += 1
            print(f"READ DIFF {who} {auth_kind} {method} {path} {extra}:\n  " + "\n  ".join(probs))
        else:
            read_same += 1

# Follow Link next bookmark on /api/v1/search/recipients?context=course_1&per_page=1
r1 = req_once(rails, "GET", f"/api/v1/search/recipients?context=course_{c1}&per_page=1", "teacher", "token")
m_next = re.search(r'<http://[^/]+(/[^>]+)>;\s*rel="next"', r1[1].get("link", ""))
if m_next:
    next_path = m_next.group(1)
    a = req_once(rails, "GET", next_path, "teacher", "token")
    b = req_once(rust, "GET", next_path, "teacher", "token")
    probs = diff_pair(f"GET {next_path}", a, b)
    if probs:
        read_diffs += 1
        print(f"READ DIFF bookmark {next_path}:\n  " + "\n  ".join(probs))
    else:
        read_same += 1

# ---------------------------------------------------------------------------
# 2. HTML / XHR page parity cases (GET /conversations, GET /search/all_courses)
# ---------------------------------------------------------------------------
for who in ["teacher", "student1"]:
    subprocess.run(restore_cmd, shell=True, check=True)
    a = req_once(rails, "GET", "/conversations", who, "session")
    state_a = subprocess.check_output(state_cmd, shell=True, text=True)
    subprocess.run(restore_cmd, shell=True, check=True)
    b = req_once(rust, "GET", "/conversations", who, "session")
    state_b = subprocess.check_output(state_cmd, shell=True, text=True)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails {a[0]} rust {b[0]}")
    if a[1].get("content-type") != b[1].get("content-type"):
        probs.append(f"content-type rails {a[1].get('content-type')!r} rust {b[1].get('content-type')!r}")
    ea, eb = extract_env(a[2]), extract_env(b[2])
    if ea is None or eb is None:
        probs.append(f"missing ENV json (rails={ea is not None}, rust={eb is not None})")
    else:
        if ea.get("CONVERSATIONS") != eb.get("CONVERSATIONS"):
            probs.append(f"ENV.CONVERSATIONS differs:\n  rails: {json.dumps(ea.get('CONVERSATIONS'), sort_keys=True)}\n  rust:  {json.dumps(eb.get('CONVERSATIONS'), sort_keys=True)}")
    if state_a != state_b:
        probs.append(f"DB state differs:\n  rails:\n{state_a}\n  rust:\n{state_b}")
    if probs:
        read_diffs += 1
        print(f"PAGE DIFF {who} GET /conversations:\n  " + "\n  ".join(probs))
    else:
        read_same += 1

for path, extra in [
    ("/search/all_courses", None),
    ("/search/all_courses", {"X-Requested-With": "XMLHttpRequest"}),
    ("/search/all_courses?search=Intro", {"X-Requested-With": "XMLHttpRequest"}),
    ("/search/all_courses?public_only=1", {"X-Requested-With": "XMLHttpRequest"}),
    ("/search/all_courses?open_enrollment_only=1", {"X-Requested-With": "XMLHttpRequest"}),
]:
    a = req_once(rails, "GET", path, "teacher", "session", None, extra)
    b = req_once(rust, "GET", path, "teacher", "session", None, extra)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status rails {a[0]} rust {b[0]}")
    if a[1].get("content-type") != b[1].get("content-type"):
        probs.append(f"content-type rails {a[1].get('content-type')!r} rust {b[1].get('content-type')!r}")
    if a[1].get("link") != b[1].get("link"):
        probs.append(f"link rails {a[1].get('link')!r} rust {b[1].get('link')!r}")
    if extra and extra.get("X-Requested-With") == "XMLHttpRequest":
        # Check same course names appear in XHR partial
        for cname in ["Intro Computer Science", "Public Design", "Advanced Databases"]:
            in_a = cname.encode() in a[2]
            in_b = cname.encode() in b[2]
            if in_a != in_b:
                probs.append(f"course {cname!r}: rails={in_a} rust={in_b}")
    if probs:
        read_diffs += 1
        print(f"CATALOG DIFF GET {path} {extra}:\n  " + "\n  ".join(probs))
    else:
        read_same += 1

# ---------------------------------------------------------------------------
# 3. Write parity cases (with DB restore + DB state diff)
# ---------------------------------------------------------------------------
write_cases = [
    # GET /api/v1/conversations/:id auto_mark_as_read=true (default)
    ("GET", f"/api/v1/conversations/{cp}", "student1", "token", None, None),

    # POST /api/v1/conversations
    ("POST", "/api/v1/conversations", "teacher", "token",
     {"recipients": [str(s2_id)], "body": "New private hello", "context_code": f"course_{c1}"}, None),
    ("POST", "/api/v1/conversations", "teacher", "token",
     {"recipients": [str(s1_id), str(s2_id)], "body": "New group msg", "subject": "New Group", "group_conversation": True, "context_code": f"course_{c1}"}, None),
    ("POST", "/api/v1/conversations", "teacher", "token",
     {"recipients": [str(s1_id)], "body": "Forced new thread", "subject": "Forced", "force_new": True, "context_code": f"course_{c1}"}, None),
    ("POST", "/api/v1/conversations", "teacher", "token",
     {"recipients": [f"course_{c1}_students"], "body": "Hello all students", "group_conversation": True, "context_code": f"course_{c1}"}, None),
    ("POST", "/api/v1/conversations", "teacher", "token",
     {"recipients": [str(s1_id)], "body": ""}, None),
    ("POST", "/api/v1/conversations", "teacher", "token",
     {"recipients": [], "body": "No recipients"}, None),
    ("POST", "/api/v1/conversations", "teacher", "token",
     {"recipients": [str(s1_id)], "body": "Long subject", "subject": "x" * 256, "group_conversation": True}, None),
    ("POST", "/api/v1/conversations", "student3", "token",
     {"recipients": [str(s1_id)], "body": "Cross course denied"}, None),

    # POST /conversations (web session route)
    ("POST", "/conversations", "teacher", "session",
     f"recipients[]={s2_id}&body=Web+hello&context_code=course_{c1}",
     {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}),

    # PUT /api/v1/conversations/:id
    ("PUT", f"/api/v1/conversations/{cp}", "student1", "token",
     {"conversation": {"workflow_state": "read", "starred": True}}, None),
    ("PUT", f"/api/v1/conversations/{cg}", "teacher", "token",
     {"conversation": {"workflow_state": "archived", "subscribed": False, "subject": "Renamed Group"}}, None),
    ("PUT", f"/api/v1/conversations/{cp}", "student3", "token",
     {"conversation": {"workflow_state": "read"}}, None),

    # DELETE /api/v1/conversations/:id
    ("DELETE", f"/api/v1/conversations/{cp}", "student1", "token", None, None),
    ("DELETE", f"/api/v1/conversations/{cp}", "student3", "token", None, None),

    # POST /api/v1/conversations/:id/add_message
    ("POST", f"/api/v1/conversations/{cp}/add_message", "teacher", "token",
     {"body": "Follow up message"}, None),
    ("POST", f"/api/v1/conversations/{cp}/add_message", "teacher", "token",
     {"body": "Follow up with attachment", "attachment_ids": [s["att2_id"]]}, None),
    ("POST", f"/api/v1/conversations/{cp}/add_message", "teacher", "token",
     {"body": "Follow up with media", "media_comment_id": "m-new999", "media_comment_type": "video"}, None),
    ("POST", f"/api/v1/conversations/{cp}/add_message", "teacher", "token",
     {"body": "Forwarded media msg", "forwarded_message_ids": [s["m_media"]]}, None),
    ("POST", f"/api/v1/conversations/{cg}/add_message", "student1", "token",
     {"body": "Reply with included", "included_messages": [s["m_grp1"]]}, None),
    ("POST", f"/api/v1/conversations/{cp}/add_message", "teacher", "token",
     {"body": ""}, None),

    # POST /api/v1/conversations/:id/add_recipients
    ("POST", f"/api/v1/conversations/{cg}/add_recipients", "teacher", "token",
     {"recipients": [str(obs_id)]}, None),
    ("POST", f"/api/v1/conversations/{cg}/add_recipients", "student1", "token",
     {"recipients": [str(s3_id)]}, None),

    # POST /api/v1/conversations/:id/remove_messages
    ("POST", f"/api/v1/conversations/{cg}/remove_messages", "student1", "token",
     {"remove": [s["m_grp1"]]}, None),
    ("POST", f"/api/v1/conversations/{cp}/remove_messages", "student1", "token",
     {"remove": [s["m_priv1"], s["m_priv2"]]}, None),

    # POST /api/v1/conversations/mark_all_as_read
    ("POST", "/api/v1/conversations/mark_all_as_read", "student1", "token", None, None),

    # PUT /api/v1/conversations (batch_update validation errors)
    ("PUT", "/api/v1/conversations", "teacher", "token", {"event": "mark_as_read"}, None),
    ("PUT", "/api/v1/conversations", "teacher", "token", {"conversation_ids": [cp], "event": "bogus"}, None),

    # DELETE /api/v1/conversations/:id/delete_for_all
    ("DELETE", f"/api/v1/conversations/{cp}/delete_for_all", "admin", "token", None, None),
    ("DELETE", f"/api/v1/conversations/{cp}/delete_for_all", "student1", "token", None, None),

    # PUT /api/v1/conversations/restore
    ("PUT", f"/api/v1/conversations/restore?user_id={s1_id}&conversation_id={cd}&message_id={s['m_del']}", "admin", "token", None, None),
    ("PUT", f"/api/v1/conversations/restore?user_id={s1_id}&conversation_id={cd}&message_id={s['m_del']}", "student1", "token", None, None),
]

write_same = write_diffs = 0
for method, path, who, auth_kind, body, extra in write_cases:
    subprocess.run(restore_cmd, shell=True, check=True)
    a = req_once(rails, method, path, who, auth_kind, body, extra)
    state_a = subprocess.check_output(state_cmd, shell=True, text=True)

    subprocess.run(restore_cmd, shell=True, check=True)
    b = req_once(rust, method, path, who, auth_kind, body, extra)
    state_b = subprocess.check_output(state_cmd, shell=True, text=True)

    probs = diff_pair(f"{method} {path}", a, b, normalize_p_ids=True)
    if state_a != state_b:
        probs.append(f"DB state differs:\n  rails:\n{state_a}\n  rust:\n{state_b}")
    if probs:
        write_diffs += 1
        print(f"WRITE DIFF {who} {method} {path}:\n  " + "\n  ".join(probs))
    else:
        write_same += 1

subprocess.run(restore_cmd, shell=True, check=True)
print(f"reads: {read_same}/{read_same + read_diffs} identical; writes: {write_same}/{write_same + write_diffs} identical")
sys.exit(1 if (read_diffs or write_diffs) else 0)
