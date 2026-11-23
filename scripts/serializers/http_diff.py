#!/usr/bin/env python3
"""HTTP parity for the routes ported on the serializers: GET
/api/v1/courses/:id/users and /api/v1/courses/:id/sections, in the shapes the
check suite sends (rust/oracle/traffic), for viewers of every kind on the
seeded world (world.rb). Sends each request to Rails and to Rust on the same
DB and reports every difference in status, the headers these actions set,
and the body bytes.
Usage: http_diff.py RAILS_URL RUST_URL WORLD_JSON DB"""
import json, random, subprocess, sys, urllib.request, urllib.error

rails, rust, world, db = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]
R = random.Random(4242)

def sql(q):
    out = subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", db, "-Atc", q],
                         check=True, capture_output=True, text=True).stdout
    return [line.split("|") for line in out.splitlines() if line]

default = sql("SELECT value FROM settings WHERE name = 'default_account_id'")[0][0]
logins = dict(sql(f"""SELECT DISTINCT ON (user_id) user_id, id FROM pseudonyms
                      WHERE account_id = {default} AND workflow_state = 'active' ORDER BY user_id, id"""))
admins = [u for (u,) in sql(f"SELECT DISTINCT user_id FROM account_users WHERE workflow_state = 'active'")]
enrolled = {}
for c, u in sql("SELECT course_id, user_id FROM enrollments ORDER BY id"):
    enrolled.setdefault(c, []).append(u)
deleted = sql("SELECT id FROM courses WHERE workflow_state = 'deleted' LIMIT 1")

def send(base, path, who, session, string_ids):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1",
         "Accept": "application/json+canvas-string-ids" if string_ids else "application/json"}
    if who and session:
        h["X-Canvas-Test-Pseudonym"] = logins[who]
    elif who:
        h["Authorization"] = "Bearer " + world["tokens"][who]
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def compare(a, b):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
    if a[2] != b[2]:
        problems.append(f"body differs:\n      rails {a[2][:600]!r}\n      rust  {b[2][:600]!r}")
    return problems

L = "%5B%5D"
STATES = "".join(f"enrollment_state{L}={s}&" for s in ["active", "completed", "inactive", "invited"])
def users_paths(course, ids):
    uid = "".join(f"&user_ids{L}={u}" for u in ids)
    return [
        f"?{STATES}enrollment_type{L}=student&enrollment_type{L}=student_view&include{L}=avatar_url&include{L}=enrollments"
        f"&include{L}=group_ids&include{L}=last_name&include{L}=first_name&per_page=100{uid}",
        f"?include_inactive=true&include{L}=avatar_url&include{L}=enrollments&include{L}=email&include{L}=observed_users"
        f"&include{L}=can_be_removed&include{L}=custom_links&per_page=50",
        f"?include{L}=avatar_url&include{L}=enrollments&include{L}=email&include{L}=observed_users&include{L}=can_be_removed"
        f"&include{L}=custom_links&include_inactive=true&page=2&per_page=3",
        f"?enrollment_type{L}=student&enrollment_type{L}=student_view&per_page=100",
        "?enrollment_type[]=teacher&enrollment_type[]=ta&include[]=avatar_url&include[]=bio&include[]=enrollments",
        "?per_page=2&enrollment_type=student",
        "?per_page=2&page=2&enrollment_type=student",
        "?include[]=enrollments", "?include[]=email", "",
        "?search_term=&enrollment_type=student&per_page=15&sort=username",
    ]
SECTIONS = ["?per_page=100", "?include[]=permissions", "?include=permissions", "?all=true&_=1700000000000",
            "?per_page=1&page=2", "?include[]=total_students&include[]=user_count&per_page=100"]

reads = []  # (who, path, session)
for c in world["courses"]:
    c = str(c)
    pool = sorted(set(enrolled.get(c, [])))
    viewers = R.sample(pool, min(4, len(pool))) + R.sample(admins, min(1, len(admins))) + [str(R.choice(world["users"]))]
    viewers = [v for v in dict.fromkeys(viewers) if v in logins] + [None]
    for who in viewers:
        ids = R.sample(pool, min(3, len(pool)))
        for q in users_paths(c, ids):
            reads.append((who, f"/api/v1/courses/{c}/users{q}", True))
        for q in SECTIONS:
            reads.append((who, f"/api/v1/courses/{c}/sections{q}", True))
    tok = next((v for v in viewers if v and v in world["tokens"]), None)
    if tok:
        reads.append((tok, f"/api/v1/courses/{c}/users?per_page=100&page=2", False))
        reads.append((tok, f"/api/v1/courses/{c}/sections?per_page=100", False))
for course in ["999999"] + [d[0] for d in deleted]:
    reads.append((next(iter(logins)), f"/api/v1/courses/{course}/users", True))
    reads.append((next(iter(logins)), f"/api/v1/courses/{course}/sections", True))

same = diffs = 0
for who, path, session in reads:
    string_ids = R.random() < 0.3
    a = send(rails, path, who, session, string_ids)
    b = send(rust, path, who, session, string_ids)
    problems = compare(a, b)
    if problems:
        diffs += 1
        print(f"GET {who} {path} session={session} string_ids={string_ids}\n  " + "\n  ".join(problems))
    else:
        same += 1
print(f"reads: {same} same, {diffs} differ, {same + diffs} total")
