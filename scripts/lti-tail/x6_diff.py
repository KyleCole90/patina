"""Gate 1: external_tools#finished (course, account, group), #migration_info
(course and account, idle and mid-migration) and POST #resource_selection.
Each server has its own fixture rows. Compared: status, Location, content
type and body with per-server ids replaced by names and per-request values
masked (CSRF, request ids, OAuth nonce/timestamp/signature, form ids).
Usage: RAILS RUST SETUP_JSON"""
import difflib, json, re, sys, urllib.error, urllib.parse, urllib.request
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)
def call(base, method, path, p, accept, data=None):
    h = {"Host": "www.example.com", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    if data is not None: h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    hdr = (r.headers.get("Cache-Control"), r.headers.get("Link"))
    return r.status, r.headers.get("Location"), (r.headers.get("Content-Type") or "").split(";")[0], r.read().decode(), hdr
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'tool_(content|form)_\d+',
       r'data-tool-wrapper-id="[0-9a-f-]+"', r'"LTI_TOOL_FORM_ID":"\d+"', r'"current_user_uuid":"[^"]*"',
       r'"current_user_usage_metrics_id":"[^"]*"', r'"user_cache_key":"[^"]*"', r'"anonymous_id":"[^"]*"',
       r'name="oauth_(nonce|timestamp|signature)" id="oauth_\w+" value="[^"]*"']
def norm(t, side):
    w = S[side]
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    for k in sorted(w, key=lambda k: -len(str(w[k]))):
        t = re.sub(rf"(?<![\d.]){w[k]}(?!\d)", k.upper(), t) if w[k] >= 100 else t
    t = re.sub(r"\b[0-9a-f]{40}\b", "H40", t)
    # rows a request creates, and the write times
    t = re.sub(r'^\{"id":\d+', '{"id":NEW', t)
    t = re.sub(r'"identity_hash":"[0-9a-f]{64}"', '"identity_hash":"H64"', t)
    t = re.sub(r'"(created_at|updated_at)":"[^"]+"', r'"\1":"T"', t)
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
H, J = "text/html", "application/json"
cases = [
    ("finished course teacher", "GET", "/courses/{course}/external_tools/{tool}/finished?lti_msg=done+%3Cb%3E", "t", H, None),
    ("finished course error", "GET", "/courses/{course}/external_tools/{tool}/finished?lti_errormsg=bad%26worse", "t", H, None),
    ("finished course outsider", "GET", "/courses/{course}/external_tools/{tool}/finished", "o", H, None),
    ("finished course logged out", "GET", "/courses/{course}/external_tools/{tool}/finished", None, H, None),
    ("finished account admin", "GET", "/accounts/{sub}/external_tools/{tool}/finished", "a", H, None),
    ("finished account logged out", "GET", "/accounts/{sub}/external_tools/{tool}/finished", None, H, None),
    ("finished group member", "GET", "/groups/{group}/external_tools/{tool}/finished?lti_msg=ok", "s", H, None),
    ("finished group outsider", "GET", "/groups/{group}/external_tools/{tool}/finished", "o", H, None),
    ("migration_info course idle", "GET", "/api/v1/courses/{course}/external_tools/{tool}/migration_info", "t", J, None),
    ("migration_info course running", "GET", "/api/v1/courses/{course}/external_tools/{moving}/migration_info", "t", J, None),
    ("migration_info account running", "GET", "/api/v1/accounts/{sub}/external_tools/{moving}/migration_info", "a", J, None),
    ("migration_info beyond u64", "GET", "/api/v1/accounts/{sub}/external_tools/{wide}/migration_info", "a", J, None),
    ("migration_info missing tool", "GET", "/api/v1/courses/{course}/external_tools/999999999/migration_info", "t", J, None),
    ("migration_info student", "GET", "/api/v1/courses/{course}/external_tools/{tool}/migration_info", "s", J, None),
    ("migration_info outsider", "GET", "/api/v1/courses/{course}/external_tools/{tool}/migration_info", "o", J, None),
    ("migration_info logged out", "GET", "/api/v1/courses/{course}/external_tools/{tool}/migration_info", None, J, None),
    ("migration_info account logged out", "GET", "/api/v1/accounts/{sub}/external_tools/{moving}/migration_info", None, J, None),
    ("index course JSON", "GET", "/courses/{course}/external_tools", "t", J, None),
    ("index course JSON student", "GET", "/courses/{course}/external_tools", "s", J, None),
    ("index course JSON outsider", "GET", "/courses/{course}/external_tools", "o", J, None),
    ("index course JSON logged out", "GET", "/courses/{course}/external_tools", None, J, None),
    ("index course HTML (406)", "GET", "/courses/{course}/external_tools", "t", H, None),
    ("index account JSON", "GET", "/accounts/{sub}/external_tools", "a", J, None),
    ("index account JSON non-admin", "GET", "/accounts/{sub}/external_tools", "t", J, None),
    ("index group JSON", "GET", "/groups/{group}/external_tools", "s", J, None),
    ("index group JSON outsider", "GET", "/groups/{group}/external_tools", "o", J, None),
    ("POST resource_selection teacher", "POST", "/courses/{course}/external_tools/{tool}/resource_selection", "t", H, b"launch_type=resource_selection"),
    ("POST resource_selection student", "POST", "/courses/{course}/external_tools/{tool}/resource_selection", "s", H, b""),
    ("web create teacher", "POST", "/courses/{course}/external_tools", "t", J,
     b"external_tool[name]=Made&external_tool[consumer_key]=ck&external_tool[shared_secret]=ss&external_tool[url]=http://made.example.com/l&external_tool[privacy_level]=public&custom_fields[a]=1"),
    ("web create student", "POST", "/courses/{course}/external_tools", "s", J, b"external_tool[name]=No"),
    ("web update teacher", "PUT", "/courses/{course}/external_tools/{tool}", "t", J, b"external_tool[name]=Renamed&external_tool[description]=d"),
    ("web update student", "PUT", "/courses/{course}/external_tools/{tool}", "s", J, b"external_tool[name]=No"),
    ("web update HTML (406)", "PUT", "/courses/{course}/external_tools/{tool}", "t", H, b"external_tool[name]=Html"),
    ("web update account admin", "PATCH", "/accounts/{sub}/external_tools/{moving}", "a", J, b"external_tool[description]=moved"),
    ("api create logged out", "POST", "/api/v1/courses/{course}/external_tools", None, J, b"name=x"),
    ("web update logged out", "PUT", "/courses/{course}/external_tools/{tool}", None, J, b""),
    ("web update missing tool", "PUT", "/courses/{course}/external_tools/999999999", "t", J, b""),
    ("web destroy student", "DELETE", "/courses/{course}/external_tools/{tool}", "s", J, b""),
    ("web destroy teacher", "DELETE", "/courses/{course}/external_tools/{tool}", "t", J, b""),
]
same = 0
for name, method, path, who, accept, data in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        st, loc, ct, body, hdr = call(base, method, path.format(**w), w[who] if who else None, accept, data)
        res.append((st, norm(loc or "", side), ct, norm(body, side), norm(str(hdr), side)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][3][:90] if accept == J else "")
    if not ok:
        print("  rails", res[0][:3], res[0][4]); print("  rust ", res[1][:3], res[1][4])
        sa, sb = re.split(r"(?<=>)|(?<=,)", res[0][3]), re.split(r"(?<=>)|(?<=,)", res[1][3])
        print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:60]))
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
