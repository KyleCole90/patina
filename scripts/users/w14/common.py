"""Shared request helper for the wave 14 users gates."""
import json, re, urllib.error, urllib.parse, urllib.request

def send(base, method, path, who=None, form=None, accept="application/json", host="127.0.0.1:3000", token=None, json_body=None):
    h = {"Host": host, "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(who)
    if token: h["Authorization"] = f"Bearer {token}"
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    if json_body is not None:
        data = json.dumps(json_body).encode()
        h["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try: r = urllib.request.build_opener(NoRedirect).open(req, timeout=120)
    except urllib.error.HTTPError as e: r = e
    ct = (r.headers.get("content-type") or "").split(";")[0]
    if 300 <= r.status < 400:
        ct += " -> " + re.sub(r"/\d+", "/N", r.headers.get("location") or "")
    return r.status, ct, r.read().decode()

def squash(html):
    return re.sub(r"\s+", " ", html).strip()
