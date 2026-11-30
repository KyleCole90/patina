#!/usr/bin/env python3
"""Wave 14 brand-theme gate 1: the microfrontend override indicator in the
layouts (application and bare) with a real session cookie."""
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
        if isinstance(v, int) and v >= 1000: html = re.sub(rf"(?<!\d){v}(?!\d)", k.upper(), html)
    # fresh setup per side: ids and feed tokens differ; this gate is about brand output
    html = re.sub(r"(?<![0-9a-fA-F#])\d{4,}(?![0-9a-fA-F])", "N", html)
    html = re.sub(r"/feeds/(\w+)/(user|enrollment)_[A-Za-z0-9]+", r"/feeds/\1/\2_X", html)
    # allowed (w10): env::stringify_ids also stringifies PROFILE.known_user.user.id
    html = re.sub(r'("known_user":\{"user":\{"id":)"(N)"', r"\1\2", html)
    html = re.sub(r"\s+", " ", html)
    return re.sub(r">\s*<", ">\n<", html).strip()
def opener():
    jar = http.cookiejar.CookieJar()
    return urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar), NoRedirect)
def go(op, method, path, who=None, form=None, accept="text/html", forgery="0"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": forgery}
    if who: h["X-Canvas-Test-Pseudonym"] = str(S[who])
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode(); h["Content-Type"] = "application/x-www-form-urlencoded"
    try: r = op.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = norm(r.read().decode("utf-8", "replace"))
    # fresh setup per side: the shared theme's id differs
    body = re.sub(r'"id":"\d+","name":"Shared One"', '"id":"S","name":"Shared One"', body)
    return [r.status, norm(r.headers.get("Location") or ""), body]
out = []
op = opener()
A = S["account_id"]
O = "/api/v1/microfrontends/release_tag_override"
out = []
sess = opener()
out.append(["login", go(sess, "POST", "/login/canvas", form={"pseudonym_session[unique_id]": "stu@example.com", "pseudonym_session[password]": "asdfasdf1"})[:2]])
out.append(["set one", go(sess, "GET", O + "?override[canvas_career_learner]=https://assets.instructure.com/test")[:2]])
out.append(["dashboard", go(sess, "GET", "/")])
out.append(["course", go(sess, "GET", f"/courses/{S['course']}")])
out.append(["dashboard forgery on", go(sess, "GET", "/", forgery="1")])
out.append(["set two", go(sess, "GET", O + "?override[canvas_career_learning_provider]=https://assets.instructure.com/test2")[:2]])
out.append(["dashboard two", go(sess, "GET", "/")])
out.append(["clear", go(sess, "POST", O, form={"_method": "delete"})[:2]])
out.append(["dashboard cleared", go(sess, "GET", "/")])
adm = opener()
out.append(["admin login", go(adm, "POST", "/login/canvas", form={"pseudonym_session[unique_id]": "admin@example.com", "pseudonym_session[password]": "asdfasdf1"})[:2]])
out.append(["admin set", go(adm, "GET", O + "?override[canvas_career_learner]=https://assets.instructure.com/x")[:2]])
out.append(["theme_editor bare", go(adm, "GET", f"/accounts/{A}/theme_editor")])
out.append(["account page", go(adm, "GET", f"/accounts/{A}")])
print(json.dumps(out))
