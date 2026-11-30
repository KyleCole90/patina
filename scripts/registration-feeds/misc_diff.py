#!/usr/bin/env python3
"""Wave 14 gate 1: GET /graphiql (graphql#graphiql) as graphiql_spec sends it,
and GET /simple_response.json (the take_quiz connectivity probe)."""
import http.cookiejar, json, re, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
def norm(html):
    html = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1TOK", html)
    html = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1TOK", html)
    html = re.sub(r'nonce="[^"]*"', 'nonce="N"', html)
    html = re.sub(r'"(AUTHENTICITY_TOKEN|csrf_token)":"[^"]*"', r'"\1":"TOK"', html)
    html = re.sub(r'"(page_view_update_url|request_id|X-Request-Context-Id)":"[^"]*"', r'"\1":"X"', html)
    html = re.sub(r'"(DOMAIN_ROOT_ACCOUNT_UUID|current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id|lti_id|uuid|lti_context_id)":"[^"]*"', r'"\1":"X"', html)
    html = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"T"', html)
    for k, v in S.items():
        if isinstance(v, str) and len(v) > 10: html = html.replace(v, k.upper())
    html = re.sub(r"(?<![0-9a-fA-F#])\d{4,}(?![0-9a-fA-F])", "N", html)
    html = re.sub(r"\s+", " ", html)
    return re.sub(r">\s*<", ">\n<", html).strip()
def opener():
    return urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()), NoRedirect)
def go(op, method, path, form=None, accept="text/html", xhr=False, who=None):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if who: h["X-Canvas-Test-Pseudonym"] = str(S[who])
    if xhr: h["X-Requested-With"] = "XMLHttpRequest"
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode(); h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = op.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    # allowed (w12): Rails also starts a session for a cookie-less GET (log_session_id, _normandy_session)
    cookies = sorted(c for c in (c.split("=")[0] for c in r.headers.get_all("Set-Cookie") or [] if not c.startswith("log_session_id=")) if not (method == "GET" and c.startswith("_normandy_session")))
    return [r.status, r.headers.get("Content-Type"), r.headers.get("Cache-Control"), norm(r.headers.get("Location") or ""), cookies, norm(r.read().decode("utf-8", "replace"))]
out = []
out.append(["graphiql admin", go(opener(), "GET", "/graphiql", who="admin")])
out.append(["graphiql student", go(opener(), "GET", "/graphiql", who="stu")])
out.append(["graphiql logged out", go(opener(), "GET", "/graphiql")])
out.append(["simple_response", go(opener(), "GET", "/simple_response.json?user_id=1&rnd=7825092", accept="application/json, text/javascript, */*; q=0.01", xhr=True)])
out.append(["simple_response logged in", go(opener(), "GET", "/simple_response.json?user_id=1&rnd=1", who="stu", accept="application/json", xhr=True)])
print(json.dumps(out))
