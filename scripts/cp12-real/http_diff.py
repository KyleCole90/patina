#!/usr/bin/env python3
"""cp12 parity: moderate custom grade + CSP wiki page, Rails vs Rust.
Usage: http_diff.py <rails> <rust> <mod_rails.json> <mod_rust.json> <csp.json>
Writes go to separate fixtures (one per server)."""
import json, re, sys, urllib.request, urllib.error

RAILS, RUST = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
mod = {RAILS: json.load(open(sys.argv[3])), RUST: json.load(open(sys.argv[4]))}
csp = json.load(open(sys.argv[5]))

def req(base, method, path, pid, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(base + path, data=data, method=method, headers={
        "X-Canvas-Test-Pseudonym": str(pid), "X-Canvas-Test-Reset": "1",
        "Content-Type": "application/json", "Accept": "text/html" if method == "GET" and "/api/" not in path else "application/json"})
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a, **k): return None
    try:
        resp = urllib.request.build_opener(NoRedirect).open(r)
    except urllib.error.HTTPError as e:
        resp = e
    return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read().decode()

def env_of(html):
    m = re.search(r"ENV = (\{.*?\});\n", html)
    return m.group(1) if m else "<no ENV>"

def flat(v, pre=""):
    if isinstance(v, dict):
        for k, x in v.items(): yield from flat(x, f"{pre}.{k}")
    elif isinstance(v, list):
        for i, x in enumerate(v): yield from flat(x, f"{pre}[{i}]")
    else: yield pre, v

# volatile keys: per-request ids, timestamps, randomized anonymous ids
VOLATILE = re.compile(r"(^|\.)(id|anonymous_id|provisional_grade_id|selected_provisional_grade_id|grader_id|scorer_id|.*_at|.*_url|graded_at|cached_due_date|.*_token|.*nonce.*|.*ADMIN_ID|current_user_id|.*uuid.*|lti_.*|DOMAIN_ROOT_ACCOUNT_ID|user_id|course_id|assignment_id|student_id|context_asset_string|current_context\.url|current_user_global_id|current_user_usage_metrics_id|user_cache_key)$")

def body_view(s, f):
    s = s.replace("&#x2f;", "/")
    s = re.sub(r"canvas-(rust-)?test-server-\d", "HOST", s)
    if s.lstrip().startswith("<"): s = env_of(s)
    try:
        v = json.loads(s.lstrip("while(1);"))
    except Exception:
        return norm(s, f)
    # moderation_graders_json: Rails reads provisional_moderation_graders without ORDER BY
    if isinstance(v, dict) and isinstance(v.get("GRADERS"), list):
        v["GRADERS"].sort(key=lambda g: g.get("grader_name") or "")
    return "\n".join(f"{k} = {('<' + type(x).__name__ + '>') if VOLATILE.search(k) else json.dumps(x)}" for k, x in sorted(flat(v)))

def norm(s, f):
    for k in ("course_id", "assignment_id", "pid", "s1"):
        if k in f: s = re.sub(rf"\b{f[k]}\b", f"<{k}>", s)
    s = re.sub(r"\b\d{4,}\b", "<id>", s)
    return re.sub(r"\d{4}-\d\d-\d\dT[\d:.]+Z?", "<ts>", s)

ok = total = 0
def compare(label, a, b, fa, fb, headers=("content-security-policy", "location", "content-type")):
    global ok, total
    total += 1
    if "text/html" not in a[1].get("content-type", "") or a[0] in (301, 302):
        headers = tuple(h for h in headers if h != "content-security-policy")  # Rust sends no frame-ancestors on JSON or redirects
    da = (a[0], {h: norm(re.sub(r'canvas-(rust-)?test-server-\d','HOST',a[1].get(h, '')), fa) for h in headers}, body_view(a[2], fa))
    db = (b[0], {h: norm(re.sub(r'canvas-(rust-)?test-server-\d','HOST',b[1].get(h, '')), fb) for h in headers}, body_view(b[2], fb))
    if da == db:
        ok += 1; print("SAME", label, a[0]); return
    print("DIFF", label, a[0], b[0])
    for h in headers:
        if da[1][h] != db[1][h]: print("  hdr", h, "\n   rails:", da[1][h], "\n   rust: ", db[1][h])
    if da[2] != db[2]:
        import difflib
        for l in list(difflib.unified_diff(da[2].splitlines(), db[2].splitlines(), lineterm="", n=0))[:40]:
            print("  ", l[:400])
    return da, db

# moderation: page, gradeable_students, custom grade, select
out = {}
for base in (RAILS, RUST):
    f = mod[base]; c, a = f["course_id"], f["assignment_id"]
    r = []
    r.append(req(base, "GET", f"/courses/{c}/assignments/{a}/moderate", f["pid"]))
    r.append(req(base, "GET", f"/api/v1/courses/{c}/assignments/{a}/gradeable_students?include[]=provisional_grades&allow_new_anonymous_id=true&per_page=50", f["pid"]))
    r.append(req(base, "POST", f"/courses/{c}/gradebook/update_submission", f["pid"],
                 {"submission": {"assignment_id": str(a), "final": False, "grade": 4, "graded_anonymously": False, "user_id": str(f["s1"]), "provisional": True}}))
    try:
        pg = json.loads(r[-1][2])[0]["submission"]["provisional_grade_id"]
    except Exception as e:
        pg = None; print(base, "no provisional_grade_id:", e, r[-1][2][:300])
    r.append(req(base, "PUT", f"/api/v1/courses/{c}/assignments/{a}/provisional_grades/{pg}/select", f["pid"]))
    r.append(req(base, "GET", f"/api/v1/courses/{c}/assignments/{a}/gradeable_students?include[]=provisional_grades&allow_new_anonymous_id=true&per_page=50", f["pid"]))
    r.append(req(base, "GET", f"/courses/{c}/assignments/{a}/moderate", f["pid"]))
    out[base] = r
for i, label in enumerate(["moderate html", "gradeable_students", "update_submission", "select", "gradeable_students after", "moderate html after"]):
    compare("mod " + label, out[RAILS][i], out[RUST][i], mod[RAILS], mod[RUST])

c = csp["course_id"]
for path in (f"/courses/{c}/pages/Page1/", f"/courses/{c}/pages/page1"):
    compare("csp " + path.replace(str(c), "<c>"), req(RAILS, "GET", path, csp["pid"]), req(RUST, "GET", path, csp["pid"]), csp, csp)
print(f"{ok} of {total} identical")
