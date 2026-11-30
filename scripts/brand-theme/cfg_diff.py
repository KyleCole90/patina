#!/usr/bin/env python3
"""Wave 14 brand-theme gate 1: brand_configs (theme-preview, index, create,
save_to_user_session, destroy, save_to_account) and the pages a session
preview or a stored config changes, with a real session cookie."""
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
def go(op, method, path, who=None, form=None, accept="text/html"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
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
def j(r):
    r[2] = re.sub(r'"id":"\d+","name":"Shared One"', '"id":"S","name":"Shared One"', r[2]) if isinstance(r[2], str) else r[2]
    try: return [r[0], r[1], json.loads(r[2])]
    except Exception: return r
A, SUB = S["account_id"], S["sub"]
out = []
out.append(["stu theme-preview", go(opener(), "GET", f"/accounts/{A}/theme-preview?editing_brand_config=1", "stu")[:2]])
out.append(["stu brand_configs", go(opener(), "GET", f"/accounts/{A}/brand_configs", "stu")[:2]])
out.append(["stu create", go(opener(), "POST", f"/accounts/{A}/brand_configs", "stu", form={"brand_config[variables][ic-brand-primary]": "#111"}, accept="application/json")[:2]])
out.append(["theme-preview", go(opener(), "GET", f"/accounts/{A}/theme-preview?editing_brand_config=1", "admin")])
out.append(["theme-preview/", go(opener(), "GET", f"/accounts/{A}/theme-preview/?editing_brand_config=1", "admin")])
out.append(["sub theme-preview", go(opener(), "GET", f"/accounts/{SUB}/theme-preview?editing_brand_config=1", "admin")[:2]])
out.append(["index", go(opener(), "GET", f"/accounts/{A}/brand_configs", "admin")])
# header login, no session cookie: the store starts a session
out.append(["cookieless save starter", go(opener(), "POST", f"/accounts/{A}/brand_configs/save_to_user_session", "admin", form={"brand_config_md5": S["starter"]})[:2]])
sess = opener()
out.append(["login", go(sess, "POST", "/login/canvas", form={"pseudonym_session[unique_id]": "admin@example.com", "pseudonym_session[password]": "asdfasdf1"})[:2]])
out.append(["create existing", j(go(sess, "POST", f"/accounts/{A}/brand_configs", form={"brand_config[variables][ic-brand-global-nav-bgd]": "#123456"}, accept="application/json"))])
out.append(["create new", j(go(sess, "POST", f"/accounts/{A}/brand_configs", form={"brand_config[variables][ic-brand-primary]": "#dc6969", "brand_config[variables][ic-brand-font-color-dark]": "", "js_overrides": "", "css_overrides": "", "mobile_js_overrides": "", "mobile_css_overrides": ""}, accept="application/json"))])
out.append(["create empty", j(go(sess, "POST", f"/accounts/{A}/brand_configs", form={"brand_config[variables][ic-brand-primary]": ""}, accept="application/json"))])
m = re.search(r'md5.{1,6}?([0-9a-f]{32})', str(out[-2][1][2]))
md5 = m.group(1) if m else None
out.append(["save_to_user_session", go(sess, "POST", f"/accounts/{A}/brand_configs/save_to_user_session", form={"brand_config_md5": md5 or ""})[:2]])
out.append(["theme_editor", go(sess, "GET", f"/accounts/{A}/theme_editor")])
out.append(["preview theme-preview", go(sess, "GET", f"/accounts/{A}/theme-preview?editing_brand_config=1")])
out.append(["preview login", go(sess, "GET", "/login/canvas?instructure_identity=false&previewing_from_themeeditor=true")])
out.append(["destroy", go(sess, "DELETE", f"/accounts/{A}/brand_configs")[:2]])
out.append(["index after destroy", go(sess, "GET", f"/accounts/{A}/brand_configs")])
out.append(["save default", go(sess, "POST", f"/accounts/{A}/brand_configs/save_to_user_session", form={"brand_config_md5": ""})[:2]])
out.append(["theme_editor default", go(sess, "GET", f"/accounts/{A}/theme_editor")])
out.append(["save starter", go(sess, "POST", f"/accounts/{A}/brand_configs/save_to_user_session", form={"brand_config_md5": S["starter"]})[:2]])
out.append(["save_to_account", j(go(sess, "POST", f"/accounts/{A}/brand_configs/save_to_account", accept="application/json"))])
out.append(["save starter again", go(sess, "POST", f"/accounts/{A}/brand_configs/save_to_user_session", form={"brand_config_md5": S["starter"]})[:2]])
out.append(["form destroy", go(sess, "POST", f"/accounts/{A}/brand_configs", form={"_method": "delete"})[:2]])
out.append(["index after form destroy", go(sess, "GET", f"/accounts/{A}/brand_configs")])
out.append(["index after save", go(sess, "GET", f"/accounts/{A}/brand_configs")])
print(json.dumps(out))
