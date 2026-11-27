#!/usr/bin/env python3
"""Gate 1 for Lti::IMS::ToolSettingController (show & update)."""
import base64, difflib, hashlib, hmac, json, sys, time, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))

SIMPLE = "application/vnd.ims.lti.v2.toolsettings.simple+json"
FULL = "application/vnd.ims.lti.v2.toolsettings+json"


def oauth_escape(v):
    return urllib.parse.quote(str(v), safe="-._~")


def oauth1_header(method, url, key, secret, body=b""):
    parsed = urllib.parse.urlsplit(url)
    base_url = f"{parsed.scheme}://{parsed.netloc}{parsed.path}"
    qparams = urllib.parse.parse_qsl(parsed.query, keep_blank_values=True)
    oparams = [
        ("oauth_consumer_key", key),
        ("oauth_nonce", "nonce123456"),
        ("oauth_signature_method", "HMAC-SHA1"),
        ("oauth_timestamp", str(int(time.time()))),
        ("oauth_version", "1.0"),
    ]
    if body:
        bh = base64.b64encode(hashlib.sha1(body).digest()).decode()
        oparams.append(("oauth_body_hash", bh))
    all_params = sorted((oauth_escape(k), oauth_escape(v)) for k, v in qparams + oparams)
    norm_params = "&".join(f"{k}={v}" for k, v in all_params)
    sig_base = "&".join([method.upper(), oauth_escape(base_url), oauth_escape(norm_params)])
    sig_key = f"{oauth_escape(secret)}&".encode()
    sig = base64.b64encode(hmac.new(sig_key, sig_base.encode(), hashlib.sha1).digest()).decode()
    oparams.append(("oauth_signature", sig))
    return "OAuth " + ", ".join(f'{k}="{oauth_escape(v)}"' for k, v in oparams)


def send(base, method, path, accept, auth=None, content_type=None, body=None):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": accept,
    }
    if auth:
        h["Authorization"] = auth
    if content_type:
        h["Content-Type"] = content_type
    data = body.encode() if isinstance(body, str) else body
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    ct = (r.headers.get("Content-Type") or "").split(";")[0].strip()
    return r.status, ct, r.read()


def norm(raw):
    text = raw.decode("utf-8", errors="replace").strip()
    if not text:
        return ""
    try:
        return json.loads(text)
    except Exception:
        return text


bearer = f"Bearer {s['bearer_jwt']}"
bad_bearer = "Bearer invalid.jwt.token"
disabled_bearer = f"Bearer {s['disabled_jwt']}"
oauth_url = f"http://www.example.com/api/lti/tool_settings/{s['link_id']}.json"
oauth_ok = oauth1_header("GET", oauth_url, s["tp_guid"], s["tp_secret"])
oauth_bad = oauth1_header("GET", oauth_url, s["tp_guid"], "wrong_secret")

single_graph = json.dumps({
    "@context": "http://purl.imsglobal.org/ctx/lti/v2/ToolSettings",
    "@graph": [{
        "@type": "LtiLink",
        "@id": f"http://www.example.com/api/lti/tool_settings/{s['upd_id']}",
        "custom": {"link": "updated_graph"},
    }],
})
multi_graph = json.dumps({
    "@context": "http://purl.imsglobal.org/ctx/lti/v2/ToolSettings",
    "@graph": [
        {"@type": "LtiLink", "@id": "http://x/1", "custom": {"a": 1}},
        {"@type": "ToolProxyBinding", "@id": "http://x/2", "custom": {"b": 2}},
    ],
})

cases = [
    ("show_simple_bearer", "GET", f"/api/lti/tool_settings/{s['link_id']}.json", SIMPLE, bearer, None, None),
    ("show_full_bearer", "GET", f"/api/lti/tool_settings/{s['link_id']}.json", FULL, bearer, None, None),
    ("show_by_account_binding_full", "GET", f"/api/lti/tool_proxy/{s['tp_guid']}/accounts/{s['root_id']}/tool_setting.json", FULL, bearer, None, None),
    ("show_link_bubble_distinct_full", "GET", f"/api/lti/tool_settings/{s['link_id']}.json?bubble=distinct", FULL, bearer, None, None),
    ("show_link_bubble_distinct_simple", "GET", f"/api/lti/tool_settings/{s['link_id']}.json?bubble=distinct", SIMPLE, bearer, None, None),
    ("show_link_bubble_all_full", "GET", f"/api/lti/tool_settings/{s['link_id']}.json?bubble=all", FULL, bearer, None, None),
    ("show_link_bubble_all_simple_400", "GET", f"/api/lti/tool_settings/{s['link_id']}.json?bubble=all", SIMPLE, bearer, None, None),
    ("show_bubble_pop_400", "GET", f"/api/lti/tool_settings/{s['link_id']}.json?bubble=pop", FULL, bearer, None, None),
    ("show_binding_distinct", "GET", f"/api/lti/tool_settings/{s['binding_id']}.json?bubble=distinct", FULL, bearer, None, None),
    ("show_proxy_all", "GET", f"/api/lti/tool_settings/{s['proxy_id']}.json?bubble=all", FULL, bearer, None, None),
    ("show_not_found_404", "GET", "/api/lti/tool_settings/99999999.json", FULL, bearer, None, None),
    ("show_by_resource_link", "GET", f"/api/lti/tool_proxy/{s['tp_guid']}/accounts/{s['root_id']}/resource_link_id/res-link-1/tool_setting.json", SIMPLE, bearer, None, None),
    ("show_by_account_binding", "GET", f"/api/lti/tool_proxy/{s['tp_guid']}/accounts/{s['root_id']}/tool_setting.json", SIMPLE, bearer, None, None),
    ("show_by_proxy_guid", "GET", f"/api/lti/tool_proxy/{s['tp_guid']}/tool_setting.json", SIMPLE, bearer, None, None),
    ("show_wrong_guid_401", "GET", f"/api/lti/tool_proxy/{s['disabled_guid']}/tool_setting.json", SIMPLE, bearer, None, None),
    ("update_bubble_400", "PUT", f"/api/lti/tool_settings/{s['upd_id']}.json?bubble=all", SIMPLE, bearer, SIMPLE, '{"link":"x"}'),
    ("update_multi_graph_400", "PUT", f"/api/lti/tool_settings/{s['upd_id']}.json", SIMPLE, bearer, FULL, multi_graph),
    ("update_single_graph_200", "PUT", f"/api/lti/tool_settings/{s['upd_id']}.json", SIMPLE, bearer, FULL, single_graph),
    ("update_simple_200", "PUT", f"/api/lti/tool_settings/{s['upd_id']}.json", SIMPLE, bearer, SIMPLE, '{"link":"updated_simple"}'),
    ("verify_updated", "GET", f"/api/lti/tool_settings/{s['upd_id']}.json", SIMPLE, bearer, None, None),
    ("refused_no_auth", "GET", f"/api/lti/tool_settings/{s['link_id']}.json", SIMPLE, None, None, None),
    ("refused_bad_bearer", "GET", f"/api/lti/tool_settings/{s['link_id']}.json", SIMPLE, bad_bearer, None, None),
    ("refused_disabled_tp", "GET", f"/api/lti/tool_settings/{s['link_id']}.json", SIMPLE, disabled_bearer, None, None),
    ("refused_bad_oauth1", "GET", f"/api/lti/tool_settings/{s['link_id']}.json", SIMPLE, oauth_bad, None, None),
]

same = 0
for name, method, path, accept, auth, ct, body in cases:
    a = send(rails, method, path, accept, auth, ct, body)
    b = send(rust, method, path, accept, auth, ct, body)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status {a[0]} vs {b[0]}")
    if a[1] != b[1]:
        probs.append(f"content-type {a[1]!r} vs {b[1]!r}")
    na, nb = norm(a[2]), norm(b[2])
    if na != nb:
        diff = list(
            difflib.unified_diff(
                json.dumps(na, indent=2, sort_keys=True).splitlines(),
                json.dumps(nb, indent=2, sort_keys=True).splitlines(),
                fromfile="rails",
                tofile="rust",
                lineterm="",
                n=2,
            )
        )
        probs.append("body diff:\n" + "\n".join(diff[:30]))
    if probs:
        print(f"DIFF {name} ({method} {path})\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
