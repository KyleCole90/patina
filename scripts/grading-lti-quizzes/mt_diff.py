"""Gate 1: modules item_redirect for ContextExternalTool items (LTI 1.1 launch page).
Pages: both servers get the same rows and user; per-request randomness is masked as in
xt_diff.py. Rows: student one opens the must_view item on Rails, student two on Rust; their
progressions and tool asset accesses are compared. Usage: RAILS RUST FIXTURES_JSON DB"""
import difflib, json, re, subprocess, sys, urllib.error, urllib.request
RAILS, RUST, F, DB = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **kw): return None
opener = urllib.request.build_opener(NoRedirect)
def get(base, path, p):
    h = {"Host": "www.example.com", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if p: h["X-Canvas-Test-Pseudonym"] = str(p)
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read().decode()
VOL = [r'name="authenticity_token" value="[^"]*"', r'"AUTHENTICITY_TOKEN":"[^"]*"', r'"REQUEST_ID":"[^"]*"',
       r'content="[A-Za-z0-9+/=]{40,}"', r'"timeZoneOffset":-?\d+', r'"current_user_roles":\[[^\]]*\]',
       r'name="oauth_(nonce|timestamp|signature)" id="oauth_\w+" value="[^"]*"', r'tool_(content|form)_\d+',
       r'data-tool-wrapper-id="[0-9a-f-]+"', r'"LTI_TOOL_FORM_ID":"\d+"']
def norm(t):
    for pat in VOL:
        t = re.sub(pat, "VOL", t)
    t = re.sub(r"\s+", " ", t).strip()
    return re.sub(r"\s+>", ">", t.replace("> <", "><"))
def rows(u):
    prog = sql(f"select coalesce(string_agg(concat_ws(',', workflow_state, requirements_met, current_position), ';'), '') from context_module_progressions where user_id = {u} and context_module_id = {F['m2']}")
    aua = sql(f"select coalesce(string_agg(concat_ws(',', asset_code ~ '^context_external_tool_', asset_group_code, asset_category, view_score, participate_score, action_level, display_name, membership_type), ';' order by asset_code), '') from asset_user_accesses where user_id = {u} and context_id = {F['course']}")
    return [re.sub(r"\d{3,}", "N", prog), aua]
same = total = 0
cases = [("teacher", "a", F["t"]), ("teacher", "b", F["t"]), ("student", "a", F["s3"]), ("student", "b", F["s3"]), ("student", "d", F["s3"]), ("teacher", "d", F["t"]), ("student", "e", F["s3"])]
for who, k, p in cases:
    path = f"/courses/{F['course']}/modules/items/{F[k]}"
    a, b = get(RAILS, path, p), get(RUST, path, p)
    na, nb = norm(a[2]), norm(b[2])
    ok = a[0] == b[0] and a[1] == b[1] and na == nb
    total += 1; same += ok
    print("SAME" if ok else "DIFF", a[0], b[0], who, k)
    if not ok:
        sa, sb = re.split(r"(?<=>)", na), re.split(r"(?<=>)", nb)
        print("\n".join(list(difflib.unified_diff(sa, sb, "rails", "rust", lineterm="", n=1))[:60]))
path = f"/courses/{F['course']}/modules/items/{F['c']}"
a, b = get(RAILS, path, F["s1"]), get(RUST, path, F["s2"])
ra, rb = rows(F["u1"]), rows(F["u2"])
ok = a[0] == b[0] and ra == rb
total += 1; same += ok
print("SAME" if ok else "DIFF", a[0], b[0], "must_view rows", ra)
if not ok:
    print("  rails", ra); print("  rust ", rb)
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
