#!/usr/bin/env python3
"""Wave 10 Gate 1: POST/PUT /accounts/:id parity diff (Rails vs Rust).
Usage:
  w10_update_diff.py record BASE_URL SETUP_JSON OUT_JSON
  w10_update_diff.py compare RAILS_JSON RUST_JSON
Runs every request sequentially against a freshly seeded DB for Rails, then
repeats on an identically seeded DB for Rust, comparing status, Location, JSON
body, and persisted account state after every single case."""
import json, sys, urllib.error, urllib.parse, urllib.request

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None

def send(base, method, path, users, who, data=None, accept="text/html", content_type="application/x-www-form-urlencoded"):
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "0",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(users[who]["pseudonym"])
    body = None
    if data is not None:
        h["Content-Type"] = content_type
        if content_type == "application/json":
            body = json.dumps(data).encode("utf-8")
        else:
            body = urllib.parse.urlencode(data, doseq=True).encode("utf-8")
    req = urllib.request.Request(base + path, data=body, headers=h, method=method)
    try:
        r = urllib.request.build_opener(NoRedirect).open(req, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("location"), r.read().decode("utf-8", "replace")

def norm_json(text):
    try:
        obj = json.loads(text)
    except Exception:
        return text
    if isinstance(obj, dict) and isinstance(obj.get("account"), dict):
        for k in ("id", "root_account_id", "parent_account_id", "uuid", "lti_guid", "created_at", "updated_at"):
            obj["account"].pop(k, None)
    return obj

def snapshot_account(base, users, acct_id):
    st, _, body = send(base, "GET", f"/api/v1/accounts/{acct_id}?includes[]=services", users, "site_admin", accept="application/json")
    st2, _, settings = send(base, "GET", f"/api/v1/accounts/{acct_id}/settings", users, "site_admin", accept="application/json")
    st3, _, aup = send(base, "GET", "/api/v1/acceptable_use_policy", users, "site_admin", accept="application/json")
    acct_obj = json.loads(body) if st == 200 else body
    if isinstance(acct_obj, dict):
        for k in ("id", "root_account_id", "parent_account_id", "uuid", "lti_guid"):
            acct_obj.pop(k, None)
    set_obj = json.loads(settings) if st2 == 200 else settings
    aup_obj = json.loads(aup) if st3 == 200 else aup
    return {"acct_st": st, "acct": acct_obj, "set_st": st2, "settings": set_obj, "aup": aup_obj}

def build_cases(a_id, sub_id):
    return [
        ("html_tz_and_self_enrollment", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[default_time_zone]": "Lima", "account[settings][self_enrollment]": "any",
          "account[settings][prevent_course_renaming_by_teachers]": "1",
          "account[settings][allow_sending_scores_in_emails]": "0",
          "account[settings][trusted_referers]": "https://example.com,http://example.com:8080"}),
        ("html_clear_trusted_referers", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[settings][trusted_referers]": ""}),
        ("html_services_avatars_on", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[services][avatars]": "1", "account[services][google_docs_previews]": "0"}),
        ("html_ip_filters_add", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[ip_filters][campus]": "192.168.1.1/24"}),
        ("html_ip_filters_remove", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[remove_ip_filters]": "1"}),
        ("html_help_links_and_name", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[settings][help_link_name]": "Links", "account[settings][help_link_icon]": "cog",
          "account[custom_help_links][0][text]": "Custom Link", "account[custom_help_links][0][subtext]": "Sub",
          "account[custom_help_links][0][url]": "https://example.com", "account[custom_help_links][0][type]": "custom",
          "account[custom_help_links][0][available_to][]": ["user", "student"],
          "account[custom_help_links][0][is_featured]": "false", "account[custom_help_links][0][is_new]": "true",
          "account[custom_help_links][0][feature_headline]": ""}),
        ("html_help_link_default_name_cleared", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[settings][help_link_name]": "Help"}),
        ("html_inheritable_sis_syncing", "POST", f"/accounts/{a_id}", "site_admin", "text/html",
         {"_method": "put", "account[allow_sis_import]": "1",
          "account[settings][sis_syncing][value]": "1", "account[settings][sis_syncing][locked]": "1",
          "account[settings][sis_assignment_name_length_input][value]": "120",
          "account[settings][impact_account_type]": "consortium"}),
        ("html_terms_of_service_custom", "POST", f"/accounts/{a_id}", "site_admin", "text/html",
         {"_method": "put", "account[terms_of_service][terms_type]": "custom",
          "account[terms_of_service][passive]": "0",
          "account[terms_of_service][content]": "<p>Custom AUP text</p>"}),
        ("html_user_quota", "POST", f"/accounts/{a_id}", "admin", "text/html",
         {"_method": "put", "account[default_user_storage_quota_mb]": "125"}),
        ("json_sub_account_rename", "PUT", f"/accounts/{sub_id}", "admin", "application/json",
         {"account[name]": "W10 Update Sub (edited)"}),
        ("json_validation_error_separators", "PUT", f"/accounts/{a_id}", "admin", "application/json",
         {"account[settings][decimal_separator][value]": ".", "account[settings][thousand_separator][value]": ""}),
        ("refused_student_json", "PUT", f"/accounts/{sub_id}", "student", "application/json",
         {"account[name]": "Hacked"}),
        ("refused_student_html", "POST", f"/accounts/{a_id}", "student", "text/html",
         {"_method": "put", "account[name]": "Hacked"}),
        ("refused_anon_json", "PUT", f"/accounts/{sub_id}", None, "application/json",
         {"account[name]": "Hacked"}),
        ("refused_anon_html", "POST", f"/accounts/{a_id}", None, "text/html",
         {"_method": "put", "account[name]": "Hacked"}),
    ]

mode = sys.argv[1]
if mode == "record":
    base = sys.argv[2].rstrip("/")
    S = json.load(open(sys.argv[3]))
    out_path = sys.argv[4]
    a_id, sub_id, users = S["account"], S["sub"], S["users"]
    results = {}
    for name, method, path, who, accept, data in build_cases(a_id, sub_id):
        st, loc, body = send(base, method, path, users, who, data=data, accept=accept)
        if loc:
            loc = loc.replace(f"/accounts/{a_id}", "/accounts/ROOT").replace(f"/accounts/{sub_id}", "/accounts/SUB")
        target_id = sub_id if f"/accounts/{sub_id}" in path else a_id
        snap = snapshot_account(base, users, target_id)
        results[name] = {
            "status": st,
            "location": loc,
            "json": norm_json(body) if accept == "application/json" else None,
            "snap": snap,
        }
    json.dump(results, open(out_path, "w"), indent=2, sort_keys=True)
elif mode == "compare":
    A = json.load(open(sys.argv[2]))
    B = json.load(open(sys.argv[3]))
    same = diff = 0
    for name in A:
        ra, rb = A[name], B[name]
        probs = []
        if ra["status"] != rb["status"]:
            probs.append(f"status rails={ra['status']} rust={rb['status']}")
        if ra["location"] != rb["location"]:
            probs.append(f"location rails={ra['location']!r} rust={rb['location']!r}")
        if ra["json"] != rb["json"]:
            probs.append(f"json rails={json.dumps(ra['json'])[:400]} rust={json.dumps(rb['json'])[:400]}")
        if ra["snap"] != rb["snap"]:
            probs.append(f"snap rails={json.dumps(ra['snap'])[:400]} rust={json.dumps(rb['snap'])[:400]}")
        if probs:
            diff += 1
            print(f"DIFF {name}: " + "; ".join(probs))
        else:
            same += 1
            print(f"same {name} status={ra['status']} loc={ra['location']!r}")
    print(f"{same} same, {diff} differ, {same + diff} total")
    sys.exit(1 if diff else 0)
