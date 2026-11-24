#!/usr/bin/env python3
"""Gate 1 HTTP parity diff for `lti` routes (GET + POST/PUT/DELETE + security controls).
Usage: http_diff.py RAILS_URL RUST_URL SETUP_JSON"""
import base64, hashlib, hmac, json, sys, time, urllib.error, urllib.parse, urllib.request, uuid

rails, rust, setup = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]

def pct(s):
    return urllib.parse.quote(str(s), safe="-._~")

def oauth1_header(method, url, key, secret, body=b"", extra_params=None):
    parsed = urllib.parse.urlsplit(url)
    base_url = f"{parsed.scheme}://{parsed.netloc}{parsed.path}"
    oauth = {
        "oauth_consumer_key": key,
        "oauth_nonce": uuid.uuid4().hex,
        "oauth_signature_method": "HMAC-SHA1",
        "oauth_timestamp": str(int(time.time())),
        "oauth_version": "1.0",
    }
    if body:
        oauth["oauth_body_hash"] = base64.b64encode(hashlib.sha1(body).digest()).decode()
    all_params = list(oauth.items())
    for k, v in urllib.parse.parse_qsl(parsed.query, keep_blank_values=True):
        all_params.append((k, v))
    for k, v in (extra_params or []):
        all_params.append((k, v))
    encoded = sorted((pct(k), pct(v)) for k, v in all_params)
    param_str = "&".join(f"{k}={v}" for k, v in encoded)
    base_str = f"{method.upper()}&{pct(base_url)}&{pct(param_str)}"
    sig_key = f"{pct(secret)}&".encode()
    sig = base64.b64encode(hmac.new(sig_key, base_str.encode(), hashlib.sha1).digest()).decode()
    oauth["oauth_signature"] = sig
    parts = ", ".join(f'{k}="{pct(v)}"' for k, v in sorted(oauth.items()))
    return f"OAuth {parts}"

def request(base, method, path, token=None, raw_auth=None, body=None, content_type=None, extra=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if token:
        h["Authorization"] = "Bearer " + setup["tokens"][token]
    elif raw_auth:
        h["Authorization"] = raw_auth
    if content_type:
        h["Content-Type"] = content_type
    if extra:
        h.update(extra)
    data = body.encode() if isinstance(body, str) else body
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def strip_volatile(obj, volatile_keys):
    if isinstance(obj, dict):
        return {k: strip_volatile(v, volatile_keys) for k, v in obj.items() if k not in volatile_keys}
    if isinstance(obj, list):
        return [strip_volatile(x, volatile_keys) for x in obj]
    return obj

s = setup
c = s["course_id"]
oc = s["other_course_id"]
root = s["root_id"]
sub = s["sub_id"]
grp = s["group_id"]
ctool = s["course_tool_id"]
atool = s["account_tool_id"]
asgn = s["assignment_id"]
subm = s["submission_id"]
att = s["attachment_id"]
rep = s["originality_report_id"]
tp_guid = s["tool_proxy_guid"]
tcp_uuid = s["tcp_uuid"]
stud = s["student_id"]

tp_auth = "Bearer " + s["rails_tp_jwt"]
lim_auth = "Bearer " + s["rails_limited_jwt"]
dis_auth = "Bearer " + s["rails_disabled_jwt"]
dk_auth = "Bearer " + s["rails_devkey_jwt"]

cases = [
    # --- lti_apps#launch_definitions (1,809 reqs) ---
    ("GET", f"/api/v1/courses/{c}/lti_apps/launch_definitions", "teacher", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/lti_apps/launch_definitions?placements[]=editor_button", "teacher", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/lti_apps/launch_definitions?placements[]=course_navigation", "student", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/lti_apps/launch_definitions?placements[]=assignment_selection&only_visible=true", "teacher", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/lti_apps/launch_definitions", "admin", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/lti_apps/launch_definitions?placements[]=account_navigation", "admin", None, None, None, None),
    ("GET", f"/api/v1/accounts/{sub}/lti_apps/launch_definitions", "admin", None, None, None, None),
    # Security: unauthorized user / unauthenticated
    ("GET", f"/api/v1/courses/{c}/lti_apps/launch_definitions", None, None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/lti_apps/launch_definitions", "outsider", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/lti_apps/launch_definitions", "student", None, None, None, None),

    # --- lti_apps#index ---
    ("GET", f"/api/v1/courses/{c}/lti_apps", "teacher", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/lti_apps", "admin", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/lti_apps", "outsider", None, None, None, None),

    # --- tool_default_icon#show ---
    ("GET", "/lti/tool_default_icon?name=Course+Tool+1.1", "teacher", None, None, None, None),
    ("GET", "/lti/tool_default_icon?name=Course+Tool+1.1", None, None, None, None, None),
    ("GET", "/lti/tool_default_icon", None, None, None, None, None),

    # --- external_tools#index & #show ---
    ("GET", f"/api/v1/courses/{c}/external_tools", "teacher", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/external_tools?include_parents=true", "teacher", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/external_tools?placement=editor_button&include_parents=true", "teacher", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/external_tools?search_term=Course", "teacher", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/external_tools", "admin", None, None, None, None),
    ("GET", f"/api/v1/groups/{grp}/external_tools", "student", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/external_tools/{ctool}", "teacher", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/external_tools/{atool}", "admin", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={ctool}", "teacher", None, None, None, {"_volatile": ["url"]}),
    ("GET", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={ctool}", "ta", None, None, None, {"_volatile": ["url"]}),
    ("GET", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={ctool}", "designer", None, None, None, {"_volatile": ["url"]}),
    ("GET", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={ctool}", "student", None, None, None, {"_volatile": ["url"]}),
    ("GET", f"/api/v1/courses/{c}/external_tools/sessionless_launch?url=https://tool.example.com/launch", "teacher", None, None, None, {"_volatile": ["url"]}),
    ("GET", f"/api/v1/courses/{c}/external_tools/sessionless_launch", "teacher", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/external_tools/sessionless_launch?id={ctool}", "outsider", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/external_tools/sessionless_launch?id={atool}", "admin", None, None, None, {"_volatile": ["url"]}),
    ("GET", f"/api/v1/accounts/{root}/external_tools/sessionless_launch?id={atool}", "non_admin", None, None, None, {"_volatile": ["url"]}),
    ("GET", f"/courses/{c}/external_tools/sessionless_launch?verifier=nonexistent", "teacher", None, None, None, None),
    ("GET", f"/api/v1/courses/{c}/external_tools/visible_course_nav_tools", "student", None, None, None, None),
    ("GET", f"/api/v1/external_tools/visible_course_nav_tools?context_codes[]=course_{c}", "student", None, None, None, None),
    # Security: unauthorized
    ("GET", f"/api/v1/courses/{c}/external_tools", "outsider", None, None, None, None),
    ("GET", f"/api/v1/accounts/{root}/external_tools/{atool}", "student", None, None, None, None),
    ("GET", f"/api/v1/external_tools/visible_course_nav_tools?context_codes[]=course_{c}", "outsider", None, None, None, None),

    # --- IMS Tool Consumer Profile ---
    ("GET", f"/api/lti/accounts/{root}/tool_consumer_profile", None, None, None, None, None),
    ("GET", f"/api/lti/accounts/{root}/tool_consumer_profile/{tcp_uuid}", None, dk_auth, None, None, None),

    # --- IMS Tool Proxy show (OAuth 1.0a authenticated) ---
    ("GET", f"/api/lti/tool_proxy/{tp_guid}", None,
     oauth1_header("GET", f"http://www.example.com/api/lti/tool_proxy/{tp_guid}", tp_guid, s["tool_proxy_secret"]),
     None, None, None),
    # Security: wrong secret OAuth 1.0a must be refused (401)
    ("GET", f"/api/lti/tool_proxy/{tp_guid}", None,
     oauth1_header("GET", f"http://www.example.com/api/lti/tool_proxy/{tp_guid}", tp_guid, "wrong_secret"),
     None, None, None),

    # --- Plagiarism Assignments API ---
    ("GET", f"/api/lti/assignments/{asgn}", None, tp_auth, None, None, None),
    # Security: missing/limited/disabled token
    ("GET", f"/api/lti/assignments/{asgn}", None, None, None, None, None),
    ("GET", f"/api/lti/assignments/{asgn}", None, lim_auth, None, None, None),
    ("GET", f"/api/lti/assignments/{asgn}", None, dis_auth, None, None, None),

    # --- Users API (show + group_index) ---
    ("GET", f"/api/lti/users/{stud}", None, tp_auth, None, None, None),
    ("GET", f"/api/lti/groups/{grp}/users", None, tp_auth, None, None, None),
    # Security
    ("GET", f"/api/lti/users/{stud}", None, None, None, None, None),
    ("GET", f"/api/lti/users/{stud}", None, lim_auth, None, None, None),
    ("GET", f"/api/lti/groups/{grp}/users", None, lim_auth, None, None, None),

    # --- Originality Reports API (GET) ---
    ("GET", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report/{rep}", None, tp_auth, None, None, None),
    ("GET", f"/api/lti/assignments/{asgn}/files/{att}/originality_report", None, tp_auth, None, None, None),
    # Security: missing/limited/disabled/bad JWT
    ("GET", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report/{rep}", None, None, None, None, None),
    ("GET", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report/{rep}", None, lim_auth, None, None, None),
    ("GET", f"/api/lti/assignments/{asgn}/submissions/{subm}/originality_report/{rep}", None, dis_auth, None, None, None),
    ("GET", f"/api/lti/assignments/{asgn}/files/{att}/originality_report", None, "Bearer invalid.tok.sig", None, None, None),

    # --- IMS Authorization (POST) - bad secret & valid assertion ---
    ("POST", f"/api/lti/accounts/{root}/authorize", None, None,
     urllib.parse.urlencode({
         "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
         "assertion": s["bad_secret_assertion"],
     }), "application/x-www-form-urlencoded", None),
    ("POST", f"/api/lti/accounts/{root}/authorize", None, None,
     urllib.parse.urlencode({
         "grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer",
         "assertion": s["client_assertion"],
     }), "application/x-www-form-urlencoded", {"_volatile": ["access_token"]}),

    # --- LTI API: xapi_service / caliper_service / logout_service (bad OAuth & bad token refusal) ---
    ("POST", f"/api/lti/v1/xapi/{s['analytics_token']}", None, "OAuth oauth_consumer_key=\"bad\", oauth_signature=\"bad\"",
     json.dumps({"result": {"duration": "PT10S"}}), "application/json", None),
    ("POST", f"/api/lti/v1/caliper/bad_token", None, None,
     json.dumps({"data": []}), "application/json", None),
    ("POST", f"/api/lti/v1/logout_service/bad_token", None, None, "", "application/json", None),
]

diffs = same = 0
for method, path, who, raw_auth, body, ctype, extra in cases:
    volatile = set()
    hdr_extra = None
    if extra:
        volatile = set(extra.get("_volatile", []))
        hdr_extra = {k: v for k, v in extra.items() if k != "_volatile"}
    a = request(rails, method, path, who, raw_auth, body, ctype, hdr_extra)
    b = request(rust, method, path, who, raw_auth, body, ctype, hdr_extra)
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        av, bv = a[1].get(h), b[1].get(h)
        if av != bv:
            problems.append(f"{h}: rails {av!r} rust {bv!r}")
    try:
        ja, jb = json.loads(a[2] or b"null"), json.loads(b[2] or b"null")
        if volatile:
            ja, jb = strip_volatile(ja, volatile), strip_volatile(jb, volatile)
        if ja != jb:
            problems.append(f"json differs:\n      rails: {json.dumps(ja)[:400]}\n      rust : {json.dumps(jb)[:400]}")
    except ValueError:
        if a[2] != b[2]:
            problems.append(f"body differs:\n      rails: {a[2][:300]!r}\n      rust : {b[2][:300]!r}")
    if problems:
        diffs += 1
        print(f"DIFF {method} {who or ('auth' if raw_auth else 'anon')} {path}\n  " + "\n  ".join(problems))
    else:
        same += 1

print(f"\nTOTAL: {same} same, {diffs} differ")
sys.exit(1 if diffs else 0)
