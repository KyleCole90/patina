#!/usr/bin/env python3
"""Wave 10 Gate 1: PUT /api/v1/accounts/:id specialized settings + GET /settings parity diff."""
import json, sys, urllib.error, urllib.request

mode = sys.argv[1]

def req(base, method, path, pseudonym=None, body=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    if pseudonym:
        h["X-Canvas-Test-Pseudonym"] = str(pseudonym)
    data = None
    if body is not None:
        h["Content-Type"] = "application/json"
        data = json.dumps(body).encode("utf-8")
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=30)
        return r.status, r.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace")

def parse_json(s):
    try: return json.loads(s)
    except Exception: return s

if mode == "record":
    base, setup_path, out_path = sys.argv[2].rstrip("/"), sys.argv[3], sys.argv[4]
    S = json.load(sys.stdin if setup_path == "-" else open(setup_path))
    A, U = S["accounts"], S["users"]
    admin, student = U["admin"]["pseudonym"], U["student"]["pseudonym"]
    root, sub = A["root"], A["sub"]

    CASES = [
        ("get_settings_initial", "GET", f"/api/v1/accounts/{root}/settings", admin, None),
        ("pw_policy_valid", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {"password_policy": {
                "minimum_character_length": 10,
                "require_number_characters": True,
                "require_symbol_characters": True,
                "maximum_login_attempts": 5,
            }}}
        }),
        ("get_settings_after_pw", "GET", f"/api/v1/accounts/{root}/settings", admin, None),
        ("pw_policy_invalid_len", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {"password_policy": {"minimum_character_length": 3}}}
        }),
        ("pw_policy_invalid_attempts", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {"password_policy": {"maximum_login_attempts": 1}}}
        }),
        ("k5_enable_root", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {"enable_as_k5_account": {"value": True}, "use_classic_font_in_k5": {"value": True}}}
        }),
        ("get_settings_after_k5", "GET", f"/api/v1/accounts/{root}/settings", admin, None),
        ("k5_sub_account", "PUT", f"/api/v1/accounts/{sub}", admin, {
            "account": {"settings": {"enable_as_k5_account": {"value": True}}}
        }),
        ("dashboard_view_valid", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {"default_dashboard_view": "activity"}}
        }),
        ("dashboard_view_invalid", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {"default_dashboard_view": "bogus"}}
        }),
        ("ms_sync_invalid_no_tenant", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {"microsoft_sync_enabled": True}}
        }),
        ("ms_sync_valid", "PUT", f"/api/v1/accounts/{root}", admin, {
            "account": {"settings": {
                "microsoft_sync_enabled": True,
                "microsoft_sync_tenant": "contoso.onmicrosoft.com",
                "microsoft_sync_login_attribute": "email",
                "microsoft_sync_remote_attribute": "mail",
            }}
        }),
        ("get_settings_after_ms", "GET", f"/api/v1/accounts/{root}/settings", admin, None),
        ("refused_student", "PUT", f"/api/v1/accounts/{root}", student, {
            "account": {"settings": {"password_policy": {"minimum_character_length": 12}}}
        }),
        ("refused_anon", "PUT", f"/api/v1/accounts/{root}", None, {
            "account": {"settings": {"default_dashboard_view": {"value": "cards"}}}
        }),
    ]

    results = []
    for name, method, path, who, body in CASES:
        st, raw = req(base, method, path, who, body)
        results.append({"name": name, "status": st, "body": parse_json(raw)})
    json.dump(results, open(out_path, "w"), indent=2)
elif mode == "compare":
    ra = json.load(open(sys.argv[2]))
    ru = json.load(open(sys.argv[3]))
    same = diff = 0
    for a, b in zip(ra, ru):
        probs = []
        if a["status"] != b["status"]:
            probs.append(f"status rails={a['status']} rust={b['status']}")
        if a["body"] != b["body"]:
            probs.append(f"body\n    rails={json.dumps(a['body'])[:500]}\n    rust ={json.dumps(b['body'])[:500]}")
        if probs:
            diff += 1; print(f"DIFF {a['name']}\n  " + "\n  ".join(probs))
        else:
            same += 1; print(f"same {a['name']} status={a['status']}")
    print(f"{same} same, {diff} differ, {same + diff} total")
    sys.exit(1 if diff else 0)
