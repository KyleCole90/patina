#!/usr/bin/env python3
"""Wave 11 Target 3 Gate 1: accounts#settings (announcements, alerts, custom ToS),
AlertsController (account/course CRUD), and web AccountNotificationsController parity."""
import difflib, json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U = S["users"]
AID = S["account_id"]
CID = S["course_id"]
CRID = S["custom_role_id"]

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None

def req(base, method, path, who, accept="application/json", body=None, content_type=None, forgery=False):
    h = {
        "Host": "127.0.0.1:3000",
        "Accept": accept,
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Forgery": "1" if forgery else "0",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    data = None
    if body is not None:
        if isinstance(body, str):
            data = body.encode("utf-8")
        else:
            data = body
    if content_type:
        h["Content-Type"] = content_type
    r_obj = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.build_opener(NoRedirect).open(r_obj, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("location"), r.read().decode("utf-8", "replace")

def env_of(html):
    m = re.search(r"^\s*ENV = (\{.*\});\s*$", html, re.M)
    return json.loads(m.group(1)) if m else {}

def env_diff(a, b):
    ea, eb = env_of(a), env_of(b)
    out = []
    for k in sorted(set(ea) | set(eb)):
        if k in ("AUTHENTICITY_TOKEN", "csrf_token", "page_view_update_url", "request_id"):
            continue
        if ea.get(k, "<absent>") != eb.get(k, "<absent>"):
            out.append(f"ENV {k}: rails={json.dumps(ea.get(k, '<absent>'))[:500]} rust={json.dumps(eb.get(k, '<absent>'))[:500]}")
    return out

def norm_html(html):
    html = re.sub(r"^\s*ENV = \{.*\};\s*$", "ENV = <compared separately>", html, flags=re.M)
    html = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1TOK", html)
    html = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1TOK", html)
    html = re.sub(r'nonce="[^"]*"', 'nonce="N"', html)
    html = re.sub(r'"(AUTHENTICITY_TOKEN|csrf_token)":"[^"]*"', r'"\1":"TOK"', html)
    html = re.sub(r'"(page_view_update_url|request_id|X-Request-Context-Id)":"[^"]*"', r'"\1":"X"', html)
    html = html.replace("&#x2f;", "/")
    html = re.sub(r"\s+", " ", html)
    html = re.sub(r">\s*<", ">\n<", html)
    return html.rstrip().split("\n")

def scrub_ids(obj):
    if isinstance(obj, dict):
        return {k: ("<ID>" if k in ("id", "alert_id", "created_at", "updated_at") else scrub_ids(v)) for k, v in obj.items()}
    if isinstance(obj, list):
        return [scrub_ids(x) for x in obj]
    return obj

same = diff = 0

def check(tag, probs):
    global same, diff
    if probs:
        diff += 1
        print(f"DIFF {tag}\n  " + "\n  ".join(probs))
    else:
        same += 1
        print(f"same {tag}")

# 1. GET /accounts/:id/settings HTML parity (admin, site_admin w/ custom ToS, student refused, anon refused)
for who, forgery in [("admin", False), ("admin", True), ("site_admin", False), ("student", False), (None, False)]:
    path = f"/accounts/{AID}/settings"
    a = req(rails, "GET", path, who, accept="text/html", forgery=forgery)
    b = req(rust, "GET", path, who, accept="text/html", forgery=forgery)
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[1] != b[1]: probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
    if a[0] == 200 and b[0] == 200:
        probs += env_diff(a[2], b[2])
        d = [l for l in difflib.unified_diff(norm_html(a[2]), norm_html(b[2]), "rails", "rust", n=0, lineterm="")]
        if d: probs.append("\n    ".join(x[:300] for x in d[:50]))
    check(f"GET settings who={who} forgery={int(forgery)}", probs)

# 2. Alerts CRUD: Account & Course (create, update, delete, validation error, refused student/anon)
alert_payload = json.dumps({
    "alert": {
        "criteria": [
            {"criterion_type": "Interaction", "threshold": 7},
            {"criterion_type": "UngradedCount", "threshold": 3}
        ],
        "recipients": [":student", str(CRID)],
        "repetition": 2
    }
})
alert_upd_payload = json.dumps({
    "alert": {
        "criteria": [{"criterion_type": "UngradedTimespan", "threshold": 5}],
        "recipients": [":teachers"],
        "repetition": None
    }
})
alert_bad_payload = json.dumps({"alert": {"criteria": [], "recipients": []}})

for label, base_path in [("account", f"/accounts/{AID}/alerts"), ("course", f"/courses/{CID}/alerts")]:
    # Refused student & anon
    for who in ["student", None]:
        a = req(rails, "POST", base_path, who, body=alert_payload, content_type="application/json")
        b = req(rust, "POST", base_path, who, body=alert_payload, content_type="application/json")
        probs = []
        if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
        check(f"POST {label} alerts refused who={who}", probs)

    # Validation error
    a = req(rails, "POST", base_path, "admin", body=alert_bad_payload, content_type="application/json")
    b = req(rust, "POST", base_path, "admin", body=alert_bad_payload, content_type="application/json")
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[0] == 400 and b[0] == 400:
        ja, jb = json.loads(a[2]), json.loads(b[2])
        if set(ja.keys()) != set(jb.keys()):
            probs.append(f"error keys rails={ja} rust={jb}")
    check(f"POST {label} alerts invalid", probs)

    # Create -> Update -> Delete lifecycle on both Rails and Rust
    a = req(rails, "POST", base_path, "admin", body=alert_payload, content_type="application/json")
    b = req(rust, "POST", base_path, "admin", body=alert_payload, content_type="application/json")
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[0] == 200 and b[0] == 200:
        ja, jb = json.loads(a[2]), json.loads(b[2])
        if scrub_ids(ja) != scrub_ids(jb):
            probs.append(f"json rails={scrub_ids(ja)} rust={scrub_ids(jb)}")
        loc_a = re.sub(r"/alerts/\d+$", "/alerts/<ID>", a[1] or "")
        loc_b = re.sub(r"/alerts/\d+$", "/alerts/<ID>", b[1] or "")
        if loc_a != loc_b: probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
        aid_r, aid_u = ja["id"], jb["id"]
        # Update
        au = req(rails, "PUT", f"{base_path}/{aid_r}", "admin", body=alert_upd_payload, content_type="application/json")
        bu = req(rust, "PUT", f"{base_path}/{aid_u}", "admin", body=alert_upd_payload, content_type="application/json")
        uprobs = []
        if au[0] != bu[0]: uprobs.append(f"status rails={au[0]} rust={bu[0]}")
        if au[0] == 200 and bu[0] == 200:
            if scrub_ids(json.loads(au[2])) != scrub_ids(json.loads(bu[2])):
                uprobs.append(f"json rails={scrub_ids(json.loads(au[2]))} rust={scrub_ids(json.loads(bu[2]))}")
        check(f"PUT {label} alert", uprobs)
        # Delete
        ad = req(rails, "DELETE", f"{base_path}/{aid_r}", "admin")
        bd = req(rust, "DELETE", f"{base_path}/{aid_u}", "admin")
        dprobs = []
        if ad[0] != bd[0]: dprobs.append(f"status rails={ad[0]} rust={bd[0]}")
        check(f"DELETE {label} alert", dprobs)
    check(f"POST {label} alert", probs)

# 3. Web AccountNotifications create / update / delete (HTML + refused student)
form_ct = "application/x-www-form-urlencoded"
create_form = urllib.parse.urlencode([
    ("account_notification[subject]", "Web Created Notice"),
    ("account_notification[icon]", "information"),
    ("account_notification[message]", "<p>Web notice body</p>"),
    ("account_notification[start_at]", "2026-11-26T00:00:00Z"),
    ("account_notification[end_at]", "2026-12-20T00:00:00Z"),
    ("account_notification_roles[]", str(S["student_role_id"])),
])
for who in ["admin", "student"]:
    a = req(rails, "POST", f"/accounts/{AID}/account_notifications", who, accept="text/html", body=create_form, content_type=form_ct)
    b = req(rust, "POST", f"/accounts/{AID}/account_notifications", who, accept="text/html", body=create_form, content_type=form_ct)
    probs = []
    if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
    if a[1] != b[1]: probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
    check(f"POST web account_notifications who={who}", probs)

# Web update via POST _method=put
upd_form = urllib.parse.urlencode([
    ("_method", "put"),
    ("account_notification[subject]", "Updated Notice"),
    ("account_notification[icon]", "warning"),
    ("account_notification[message]", "<p>Edited body</p>"),
    ("account_notification[start_at]", "2026-11-26T00:00:00Z"),
    ("account_notification[end_at]", "2026-12-25T00:00:00Z"),
])
n1_id = S["announcements"][0]
a = req(rails, "POST", f"/accounts/{AID}/account_notifications/{n1_id}", "admin", accept="text/html", body=upd_form, content_type=form_ct)
b = req(rust, "POST", f"/accounts/{AID}/account_notifications/{n1_id}", "admin", accept="text/html", body=upd_form, content_type=form_ct)
probs = []
if a[0] != b[0]: probs.append(f"status rails={a[0]} rust={b[0]}")
if a[1] != b[1]: probs.append(f"location rails={a[1]!r} rust={b[1]!r}")
check("POST _method=put web account_notification", probs)

print(f"{same} same, {diff} differ, {same + diff} total")
sys.exit(1 if diff else 0)
