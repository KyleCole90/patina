"""Wave 14 gate helpers: requests as a test pseudonym, normalized output."""
import json, re, sys, urllib.error, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k): return None
def sort_env(t):
    # ENV key order: compared as a dict, as the earlier page gates do
    def fix(m):
        try: return m.group(1) + json.dumps(json.loads(m.group(2)), sort_keys=True, separators=(",", ":"), ensure_ascii=False) + ";"
        except Exception: return m.group(0)
    return re.sub(r"(ENV = )(\{.*?\});(?=\s*\n|\s*</script>| BRANDABLE)", fix, t)
def norm(text, ws=True):
    t = sort_env(text)
    t = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1TOK", t)
    t = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1TOK", t)
    t = re.sub(r'nonce="[^"]*"', 'nonce="N"', t)
    t = re.sub(r'"(AUTHENTICITY_TOKEN|csrf_token)":"[^"]*"', r'"\1":"TOK"', t)
    t = re.sub(r'"(page_view_update_url|request_id|X-Request-Context-Id)":"[^"]*"', r'"\1":"X"', t)
    t = re.sub(r'"(DOMAIN_ROOT_ACCOUNT_UUID|current_user_uuid|current_user_usage_metrics_id|user_cache_key|anonymous_id|uuid|rootAccountUuid)":"[^"]*"', r'"\1":"X"', t)
    t = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"T"', t)
    for k, v in sorted(S.items(), key=lambda kv: -len(str(kv[1]))):
        if isinstance(v, int) and v >= 1000: t = re.sub(rf"(?<!\d){v}(?!\d)", k.upper(), t)
        elif isinstance(v, int) and k.startswith("an_"): t = re.sub(rf'(?<=[_"/]){v}(?=["_])', k.upper(), t)
        elif isinstance(v, int): t = t.replace(f'"id":"{v}"', f'"id":"{k.upper()}"').replace(f'"id":{v},', f'"id":"{k.upper()}",')
    if not ws: return t
    t = re.sub(r"\s+", " ", t)
    return re.sub(r">\s*<", ">\n<", t).strip()
IDS = {v: k.upper() for k, v in S.items() if isinstance(v, int)}
def walk(x, key=None):
    # JSON: ids (as numbers or numeric strings) by name, strings normalized
    if isinstance(x, dict): return {k: walk(v, k) for k, v in x.items()}
    if isinstance(x, list): return [walk(v) for v in x]
    if isinstance(x, bool) or x is None: return x
    if isinstance(x, int): return IDS.get(x, x) if (x >= 1000 or key == "id" or (key or "").endswith("_id")) else x
    if isinstance(x, str):
        if key in ("uuid", "created_at", "updated_at", "anonymous_id", "lti_id"): return "X"
        if x.isdigit() and int(x) in IDS and (int(x) >= 1000 or key == "id"): return IDS[int(x)]
        return norm(x, ws=False)
    return x
def req(who, path, method="GET", body=None, accept="text/html", xhr=False, ctype=None):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if xhr: h["X-Requested-With"] = "XMLHttpRequest"
    if who: h["X-Canvas-Test-Pseudonym"] = str(S[who])
    data = None
    if body is not None:
        data = body.encode() if isinstance(body, str) else json.dumps(body).encode()
        h["Content-Type"] = ctype or ("application/x-www-form-urlencoded" if isinstance(body, str) else "application/json")
    r0 = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try: r = urllib.request.build_opener(NoRedirect).open(r0, timeout=60)
    except urllib.error.HTTPError as e: r = e
    raw = r.read().decode("utf-8", "replace")
    try: out = walk(json.loads(re.sub(r"^while\(1\);", "", raw)))
    except Exception: out = norm(raw)
    return [r.status, norm(r.headers.get("Location") or ""), out]
def run(cases):
    print(json.dumps([[c[0], req(*c[1:])] for c in cases]))
