#!/usr/bin/env python3
"""Gate 1 for siteadmin-a: diff.py RAILS_URL RUST_URL SEED_JSON DB
For each case: restore the seed (no Site Admin), send the request to one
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
                                   + [f"--exclude-table=public.{t}" for t in SKIP], text=True)

SNAP = re.sub(r'COPY public\.\S+ \([^)]+\) FROM stdin;\n\\\.\n\n?', '', subprocess.check_output(
    PG + ["pg_dump", "-U", "postgres", "-d", DB, "--data-only", "--schema=public"] + [f"--exclude-table=public.{t}" for t in SKIP], text=True))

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

C = S["course"]
CASES = [
    ("course home teacher", "teacher", f"/courses/{C}", "text/html"),
    ("course home outsider", "outsider", f"/courses/{C}", "text/html"),
    ("course home logged out", None, f"/courses/{C}", "text/html"),
    ("dashboard student", "student", "/", "text/html"),
    ("tabs api", "teacher", f"/api/v1/courses/{C}/tabs", "application/json"),
    ("tabs api outsider", "outsider", f"/api/v1/courses/{C}/tabs", "application/json"),
    ("conversations", "student", "/api/v1/conversations", "application/json"),
    ("topics api", "student", f"/api/v1/courses/{C}/discussion_topics", "application/json"),
    ("topics api logged out", None, f"/api/v1/courses/{C}/discussion_topics", "application/json"),
    ("calendar assignments", "student", f"/api/v1/calendar_events?type=assignment&context_codes[]=course_{C}&all_events=1", "application/json"),
    ("planner", "student", "/api/v1/planner/items", "application/json"),
    ("wiki page", "student", f"/courses/{C}/pages/{S['page']}", "text/html"),
    ("assignment api", "student", f"/api/v1/courses/{C}/assignments/{S['asg']}", "application/json"),
    ("activity stream", "student", "/api/v1/users/self/activity_stream", "application/json"),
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
        out[side] = (st, {h: hd.get(h) for h in HDRS}, re.sub(r'\s+', ' ', norm(body)).strip(), rows(dump()), rust_served(hd) if side == "rust" else None)
    r, r2, u = out["rails"], out["rails2"], out["rust"]
    noisy = r[2] != r2[2]
    ok = r[0] == u[0] and r[1] == u[1] and (noisy or r[2] == u[2]) and r[3] == u[3]
    sa_r = sum("'Site Admin'" in l for l in r[3]); sa_u = sum("'Site Admin'" in l for l in u[3])
    print(f"{'SAME' if ok else 'DIFF'} {name}: status {r[0]}/{u[0]} rust_served={u[4]} body={'noisy' if noisy else ('=' if r[2]==u[2] else '!=')} rows={len(r[3])}/{len(u[3])} site_admin_rows={sa_r}/{sa_u} rails_self_rows={'=' if r[3]==r2[3] else '!='}")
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
