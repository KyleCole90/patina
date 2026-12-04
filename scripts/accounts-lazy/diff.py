#!/usr/bin/env python3
"""Gate 1 for accounts-lazy: diff.py RAILS_URL RUST_URL SEED_JSON DB
For each case: restore the seed (no Default Account), send the request to one
server, dump every table, repeat on the other server, then compare the
response (status, headers, body) and the full row dump. Rails runs twice
so the fields that differ between its own runs are known."""
import difflib, json, os, re, subprocess, sys, urllib.error, urllib.request
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
from served import rust_served

RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
ONLY = sys.argv[5] if len(sys.argv) > 5 else None
PG = ["docker", "exec", "-i", "canvas-lms-postgres-1"]
SKIP = ["schema_migrations", "ar_internal_metadata", "switchman_shards"]

def dump():
    return subprocess.check_output(PG + ["pg_dump", "-U", "postgres", "-d", DB, "--data-only", "--schema=public", "--inserts", "--rows-per-insert=1"]
                                   + [f"--exclude-table=public.{t}" for t in SKIP], text=True, stderr=subprocess.DEVNULL)

SNAP = re.sub(r'COPY public\.\S+ \([^)]+\) FROM stdin;\n\\\.\n\n?', '', subprocess.check_output(
    PG + ["pg_dump", "-U", "postgres", "-d", DB, "--data-only", "--schema=public"] + [f"--exclude-table=public.{t}" for t in SKIP], text=True, stderr=subprocess.DEVNULL))

def restore():
    trunc = ("SET session_replication_role = 'replica';\n"
             "DO $$ DECLARE r record; BEGIN FOR r IN SELECT tablename FROM pg_tables WHERE schemaname='public' "
             "AND tablename NOT IN ('schema_migrations','ar_internal_metadata','switchman_shards') LOOP "
             "EXECUTE format('DELETE FROM public.%I', r.tablename); END LOOP; END $$;\n")
    subprocess.run(PG + ["psql", "-U", "postgres", "-d", DB, "-q", "-v", "ON_ERROR_STOP=1"],
                   input=trunc + SNAP + "\nSET session_replication_role = 'origin';\n", text=True, stdout=subprocess.DEVNULL, check=True)
    n = int(re.search(r'(\d+)$', DB).group(1)) + 1
    subprocess.run(["docker", "exec", "canvas-lms-redis-1", "redis-cli", "-n", str(n), "FLUSHDB"], stdout=subprocess.DEVNULL, check=True)

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None
opener = urllib.request.build_opener(NoRedirect)

def send(base, who, path, accept):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z",
         "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Domain-Root-Account": str(S["root"]), "Accept": accept}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(S[who + "_p"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h), timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    hd = {k.lower(): v for k, v in r.headers.items()}
    return r.status, hd, r.read().decode("utf-8", "replace")

def norm(t):
    t = re.sub(r"'[0-9A-Za-z]{40}(:canvas-lms)?'", "'UUID'", t)  # account uuid / lti_guid
    t = re.sub(r'"[0-9A-Za-z]{40}(:canvas-lms)?"', '"UUID"', t)
    t = re.sub(r'(csrf|nonce|request_id|session_id|authenticity_token|page_view_id)(\\?"?\s*[:=]?\s*\\?"?)[A-Za-z0-9._~+/=%-]{5,}', r'\1 U', t)
    t = re.sub(r'content="[A-Za-z0-9+/=%_-]{40,}"', 'content="TOKEN"', t)
    t = re.sub(r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', 'REQID', t)
    t = re.sub(r'while\(1\);', '', t)
    return t

def rows(d):
    return sorted(l for l in norm(d).splitlines() if l.startswith("INSERT") or l.startswith("SELECT pg_catalog.setval"))

C, R, SA, A = S["course"], S["root"], S["site_admin"], S["asg"]
J, H = "application/json", "text/html"
CASES = [
    # Account.default, created on first use (domain root account is "Root")
    ("api account default sa", "sa", "/api/v1/accounts/default", J),
    ("api account default outsider", "outsider", "/api/v1/accounts/default", J),
    ("api account default logged out", None, "/api/v1/accounts/default", J),
    ("features default sa", "sa", "/api/v1/accounts/default/features", J),
    ("features default outsider", "outsider", "/api/v1/accounts/default/features", J),
    ("dev keys default sa", "sa", "/api/v1/accounts/default/developer_keys", J),
    ("audit auth default sa", "sa", "/api/v1/audit/authentication/accounts/default", J),
    ("auth providers default sa", "sa", "/api/v1/accounts/default/authentication_providers", J),
    ("auth providers default student", "student", "/api/v1/accounts/default/authentication_providers", J),
    ("groups default sa", "sa", "/api/v1/accounts/default/groups", J),
    ("account calendar default student", "student", "/api/v1/account_calendars/default", J),
    ("outcome links default sa", "sa", "/api/v1/accounts/default/outcome_group_links", J),
    ("sis imports default sa", "sa", "/api/v1/accounts/default/sis_imports", J),
    ("accessibility default sa", "sa", "/accounts/default/accessibility", H),
    ("api account site_admin sa", "sa", "/api/v1/accounts/site_admin", J),
    ("features site_admin outsider", "outsider", "/api/v1/accounts/site_admin/features", J),
    ("features environment", "student", "/api/v1/features/environment", J),
    # flag targets (Target::existing): pages and APIs whose fallbacks changed
    ("assignments index teacher", "teacher", f"/courses/{C}/assignments", H),
    ("assignment show student", "student", f"/courses/{C}/assignments/{A}", H),
    ("assignment show teacher", "teacher", f"/courses/{C}/assignments/{A}", H),
    ("assignment edit teacher", "teacher", f"/courses/{C}/assignments/{A}/edit", H),
    ("assignment new teacher", "teacher", f"/courses/{C}/assignments/new", H),
    ("assignment show outsider", "outsider", f"/courses/{C}/assignments/{A}", H),
    ("quizzes index teacher", "teacher", f"/courses/{C}/quizzes", H),
    ("quiz show student", "student", f"/courses/{C}/quizzes/{S['quiz']}", H),
    ("quiz edit teacher", "teacher", f"/courses/{C}/quizzes/{S['quiz']}/edit", H),
    ("discussions index student", "student", f"/courses/{C}/discussion_topics", H),
    ("discussions index logged out", None, f"/courses/{C}/discussion_topics", H),
    ("wiki pages index teacher", "teacher", f"/courses/{C}/pages", H),
    ("wiki page show student", "student", f"/courses/{C}/pages/{S['page']}", H),
    ("inbox page student", "student", "/conversations", H),
    ("conversations api", "student", "/api/v1/conversations", J),
    ("account settings admin", "admin", f"/accounts/{R}/settings", H),
    ("account admin tools admin", "admin", f"/accounts/{R}/admin_tools", H),
    ("account apps admin", "admin", f"/accounts/{R}/settings/configurations", H),
    ("profile settings student", "student", "/profile/settings", H),
    ("dashboard student", "student", "/", H),
    ("pacing teacher", "teacher", f"/courses/{C}/course_pacing", H),
    ("exports page teacher", "teacher", f"/courses/{C}/content_exports", H),
    ("imports page teacher", "teacher", f"/courses/{C}/content_migrations", H),
    ("submission show student", "student", f"/courses/{C}/assignments/{A}/submissions/{S['student']}", H),
    ("assignment api student", "student", f"/api/v1/courses/{C}/assignments/{A}", J),
    ("k5 / modules teacher", "teacher", f"/courses/{C}/modules", H),
    # block editor rows (the flag itself is disabled), a student with a text_editor_preference
    ("be pages index teacher", "teacher", f"/courses/{S['course2']}/pages", H),
    ("be pages index student", "student", f"/courses/{S['course2']}/pages", H),
    ("be page show student", "student", f"/courses/{S['course2']}/pages/{S['page2']}", H),
    ("be page show teacher", "teacher", f"/courses/{S['course2']}/pages/{S['page2']}", H),
    ("be rce page show student", "student", f"/courses/{S['course2']}/pages/{S['page3']}", H),
    ("be page edit teacher", "teacher", f"/courses/{S['course2']}/pages/{S['page2']}/edit", H),
    ("be page revisions teacher", "teacher", f"/courses/{S['course2']}/pages/{S['page2']}/revisions", H),
    ("be front page student", "student", f"/courses/{S['course2']}/wiki", H),
    ("be page api student", "student", f"/api/v1/courses/{S['course2']}/pages/{S['page2']}", J),
    ("be group pages index student", "student", f"/groups/{S['group']}/pages", H),
    ("be group page show student", "student", f"/groups/{S['group']}/pages/{S['gpage']}", H),
    ("be group page edit student", "student", f"/groups/{S['group']}/pages/{S['gpage']}/edit", H),
    ("be group revisions student", "student", f"/groups/{S['group']}/pages/{S['gpage']}/revisions", H),
    ("be group front page student", "student", f"/groups/{S['group']}/wiki", H),
    ("be group page outsider", "outsider", f"/groups/{S['group']}/pages/{S['gpage']}", H),
    ("be group page logged out", None, f"/groups/{S['group']}/pages/{S['gpage']}", H),
]
HDRS = ["content-type", "location", "cache-control"]
same = 0
for name, who, path, accept in CASES:
    if ONLY and ONLY not in name:
        continue
    out = {}
    for side, base in [("rails", RAILS), ("rails2", RAILS), ("rust", RUST)]:
        restore()
        st, hd, body = send(base, who, path, accept)
        if os.environ.get("DUMP"):
            open(os.path.join(os.environ["DUMP"], f"{name.replace(' ', '_').replace('/', '_')}.{side}.html"), "w").write(norm(body))
        out[side] = (st, {h: hd.get(h) for h in HDRS}, re.sub(r'\s+', ' ', norm(body)).strip(), rows(dump()), rust_served(hd) if side == "rust" else None)
    r, r2, u = out["rails"], out["rails2"], out["rust"]
    noisy = r[2] != r2[2]
    ok = r[0] == u[0] and r[1] == u[1] and (noisy or r[2] == u[2]) and r[3] == u[3]
    sa_r = sum("'Default Account'" in l for l in r[3]); sa_u = sum("'Default Account'" in l for l in u[3])
    print(f"{'SAME' if ok else 'DIFF'} {name}: status {r[0]}/{u[0]} rust_served={u[4]} body={'noisy' if noisy else ('=' if r[2]==u[2] else '!=')} rows={len(r[3])}/{len(u[3])} default_rows={sa_r}/{sa_u} rails_self_rows={'=' if r[3]==r2[3] else '!='}")
    if ok:
        same += 1
    else:
        if r[3] != u[3]:
            print("\n".join(list(difflib.unified_diff(r[3], u[3], "rails", "rust", lineterm="", n=0))[:40]))
        if r[1] != u[1]:
            print("  headers", r[1], u[1])
        if not noisy and r[2] != u[2]:
            print("\n".join(list(difflib.unified_diff(r[2].splitlines(), u[2].splitlines(), "rails", "rust", lineterm="", n=0))[:20]))
print(f"{same} of {len([c for c in CASES if not ONLY or ONLY in c[0]])} identical")
