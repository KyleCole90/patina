#!/usr/bin/env python3
"""Wave 13 gate 1: GET /accounts/:id/sis_import (accounts#sis_import) HTML
and .json; prints normalized [status, location, body] per request."""
import json, re, sys, urllib.error, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
def norm(html):
    html = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1TOK", html)
    html = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1TOK", html)
    html = re.sub(r'nonce="[^"]*"', 'nonce="N"', html)
    html = re.sub(r'"(AUTHENTICITY_TOKEN|csrf_token)":"[^"]*"', r'"\1":"TOK"', html)
    html = re.sub(r'"(page_view_update_url|request_id|X-Request-Context-Id)":"[^"]*"', r'"\1":"X"', html)
    for k, v in S.items():
        if v >= 1000: html = re.sub(rf"(?<!\d){v}(?!\d)", k.upper(), html)
    html = re.sub(rf'"id":{S["batch"]},', '"id":BATCH,', html)
    html = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"T"', html)
    # layout whitespace (as the w12 page diffs): collapse runs, one tag per line
    html = re.sub(r"\s+", " ", html)
    html = re.sub(r'"(DOMAIN_ROOT_ACCOUNT_UUID|current_user_uuid|current_user_usage_metrics_id|user_cache_key)":"[^"]*"', r'"\1":"X"', html)
    html = re.sub(r'"anonymous_id":"[^"]*"', '"anonymous_id":"X"', html)
    return re.sub(r">\s*<", ">\n<", html).strip()
def req(who, path, accept="text/html", xhr=False):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if xhr: h["X-Requested-With"] = "XMLHttpRequest"
    if who: h["X-Canvas-Test-Pseudonym"] = str(S[who])
    try: r = urllib.request.build_opener(NoRedirect).open(urllib.request.Request(base + path, headers=h), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return [r.status, norm(r.headers.get("Location") or ""), norm(r.read().decode("utf-8", "replace"))]
a = S["account_id"]
cases = [("admin html", "admin", f"/accounts/{a}/sis_import"), ("limited html", "lim", f"/accounts/{a}/sis_import"),
         ("student html", "stu", f"/accounts/{a}/sis_import"), ("sub account", "admin", f"/accounts/{S['sub']}/sis_import"),
         ("admin json", "admin", f"/accounts/{a}/sis_import.json"),
         ("no batch xhr json", "admin", f"/accounts/{a}/sis_import"), ("current batch xhr json", "admin", f"/accounts/{S['a2']}/sis_import"),
         ("student xhr json", "stu", f"/accounts/{S['a2']}/sis_import"), ("browser-like accept", "admin", f"/accounts/{S['a2']}/sis_import")]
print(json.dumps([[n, req(w, p, "application/json, text/javascript, */*; q=0.01" if ("json" in n or "accept" in n) else "text/html", "xhr" in n)] for n, w, p in cases]))
