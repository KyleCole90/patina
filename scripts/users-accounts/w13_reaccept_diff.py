#!/usr/bin/env python3
"""Wave 13 gate 1: the terms re-accept form (PUT /api/v1/users/self as POST
_method=put with redirect_to_previous) from a real logged-in session whose
login set require_terms. Diffs status, Location, and the next page's
reaccept form and flash."""
import http.cookiejar, json, re, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None

jar = http.cookiejar.CookieJar()
op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect)
H = {"Host": "127.0.0.1:3000", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Reset": "1"}

def go(method, path, form=None, extra=None):
    h = dict(H); h.update(extra or {})
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode(); h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = op.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    return r.status, (r.headers.get("Location") or "").replace(base, "BASE"), r.read().decode("utf-8", "replace")

def page_facts(html):
    return {"reaccept": "reaccept_terms" in html, "notice": "User was successfully updated." in html}

out = []
s, loc, _ = go("POST", "/login/canvas", {"pseudonym_session[unique_id]": "nobody@example.com", "pseudonym_session[password]": "asdfasdf"})
out.append(["login", [s, loc]])
s, loc, html = go("GET", "/", extra={"Accept": "text/html"})
out.append(["dashboard before", [s, loc, page_facts(html)]])
form = {"_method": "put", "user[terms_of_use]": "1", "redirect_to_previous": "true"}
s, loc, body = go("POST", "/api/v1/users/self", form, {"Accept": "text/html", "Referer": "http://127.0.0.1:3000/"})
out.append(["reaccept", [s, loc, re.sub(r"\s+", " ", body)[:200]]])
s, loc, html = go("GET", "/", extra={"Accept": "text/html"})
out.append(["dashboard after", [s, loc, page_facts(html)]])
s, loc, html = go("GET", "/profile/settings", extra={"Accept": "text/html"})
out.append(["settings after", [s, loc, page_facts(html)]])
print(json.dumps(out))
