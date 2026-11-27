#!/usr/bin/env python3
"""Gate 1 for external_tools create/update with message_settings."""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def send(base, method, path, who, body=None, form=None):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "X-Canvas-Test-Domain-Root-Account": str(s["root_id"])}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    elif form is not None:
        data = urllib.parse.urlencode(form).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()


def norm(b, t):
    b = b.replace(f"MS Tool {t}", "MS Tool T").replace(f"MS New {t}", "MS New T")
    try:
        j = json.loads(b)
    except ValueError:
        return b
    if isinstance(j, dict):
        for k in ("id", "created_at", "updated_at", "deployment_id", "lti_context_id"):
            if j.get(k) is not None:
                j[k] = "V"
    return j


ms = [{"type": "LtiEulaRequest", "enabled": True, "target_link_uri": "http://www.example.com/ims/lti/eula"}]
c, a = s["course_id"], s["account_id"]
cases = [
    ("create_json", "admin", "POST", lambda t: f"/api/v1/courses/{c}/external_tools.json",
     lambda t: dict(body={"name": f"MS New {t}", "consumer_key": "k", "shared_secret": "s", "url": "https://ms.example.com/n", "privacy_level": "public", "message_settings": ms})),
    ("create_form", "admin", "POST", lambda t: f"/api/v1/courses/{c}/external_tools",
     lambda t: dict(form=[("name", f"MS New {t}"), ("consumer_key", "k"), ("shared_secret", "s"), ("url", "https://ms.example.com/n"), ("privacy_level", "public"),
                          ("message_settings[][type]", "LtiEulaRequest"), ("message_settings[][enabled]", "false"), ("message_settings[][target_link_uri]", "http://x.example.com/e")])),
    ("update_json", "admin", "PUT", lambda t: f"/api/v1/accounts/{a}/external_tools/{s['tools'][t]}.json",
     lambda t: dict(body={"name": f"MS Tool {t}", "message_settings": ms})),
    ("update_clear", "admin", "PUT", lambda t: f"/api/v1/accounts/{a}/external_tools/{s['tools'][t]}.json",
     lambda t: dict(body={"message_settings": None})),
    ("update_student", "student", "PUT", lambda t: f"/api/v1/accounts/{a}/external_tools/{s['tools'][t]}.json",
     lambda t: dict(body={"message_settings": ms})),
    ("show", "admin", "GET", lambda t: f"/api/v1/accounts/{a}/external_tools/{s['tools'][t]}", lambda t: {}),
]
same = 0
for name, who, m, path, kw in cases:
    ra = send(rails, m, path("r"), who, **kw("r"))
    rb = send(rust, m, path("u"), who, **kw("u"))
    na, nb = (ra[0], norm(ra[1], "r")), (rb[0], norm(rb[1], "u"))
    if na != nb:
        print(f"DIFF {name}\n  rails {json.dumps(na)[:1200]}\n  rust  {json.dumps(nb)[:1200]}")
    else:
        same += 1
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
