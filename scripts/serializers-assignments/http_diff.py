#!/usr/bin/env python3
"""HTTP parity gate for assignment_groups#index and assignments_api#index.
Sends every check-suite query shape across seeded courses and viewer roles
(student, teacher, observer, admin, outsider, anonymous) with and without
string ids, comparing status, headers, ETag presence, and body bytes.
Usage: http_diff.py RAILS_URL RUST_URL WORLD_JSON DB"""
import datetime, json, random, subprocess, sys, urllib.request, urllib.error

rails, rust, world, db = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]
R = random.Random(4242)
NOW = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

def sql(q):
    out = subprocess.run(
        ["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", db, "-Atc", q],
        check=True, capture_output=True, text=True
    ).stdout
    return [line.split("|") for line in out.splitlines() if line]

default = sql("SELECT value FROM settings WHERE name = 'default_account_id'")[0][0]
logins = dict(sql(f"""SELECT DISTINCT ON (user_id) user_id, id FROM pseudonyms
                      WHERE account_id = {default} AND workflow_state = 'active' ORDER BY user_id, id"""))
admins = [u for (u,) in sql("SELECT DISTINCT user_id FROM account_users WHERE workflow_state = 'active'")]
enrolled = {}
for c, u in sql("SELECT course_id, user_id FROM enrollments WHERE workflow_state = 'active' ORDER BY id"):
    enrolled.setdefault(c, []).append(u)
deleted = sql("SELECT id FROM courses WHERE workflow_state = 'deleted' LIMIT 1")
asgs_by_course = {}
for c, a in sql("SELECT context_id, id FROM assignments WHERE type = 'Assignment' AND workflow_state = 'published' ORDER BY id"):
    asgs_by_course.setdefault(c, []).append(a)
groups_by_course = {}
for c, g in sql("SELECT context_id, id FROM assignment_groups WHERE workflow_state <> 'deleted' ORDER BY position, id"):
    groups_by_course.setdefault(c, []).append(g)

def send(base, path, who, session, string_ids):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": NOW,
        "X-Canvas-Test-Time-Frozen": "1",
        "Accept": "application/json+canvas-string-ids" if string_ids else "application/json",
    }
    if who and session:
        h["X-Canvas-Test-Pseudonym"] = logins[who]
    elif who:
        h["Authorization"] = "Bearer " + world["tokens"][who]
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()

def normalize_allowed(status, body):
    """Normalizes the two documented non-deterministic fields:
    1. Rails 500 `error_report_id` (auto-incremented DB sequence when proxied to Rails).
    2. `assignment_visibility` order (Rails `AssignmentVisibilityService` uses SQL UNION with no ORDER BY)."""
    if status == 500:
        try:
            obj = json.loads(body)
            if isinstance(obj, dict) and "error_report_id" in obj:
                obj["error_report_id"] = 0
                return json.dumps(obj, sort_keys=False).encode()
        except Exception:
            pass
    if b'"assignment_visibility":[' in body:
        try:
            def norm(v):
                if isinstance(v, list):
                    return [norm(x) for x in v]
                if isinstance(v, dict):
                    out = {}
                    for k, val in v.items():
                        if k == "assignment_visibility" and isinstance(val, list):
                            out[k] = sorted(val)
                        else:
                            out[k] = norm(val)
                    return out
                return v
            return json.dumps(norm(json.loads(body)), separators=(",", ":")).encode()
        except Exception:
            pass
    return body

def compare(a, b):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if ("etag" in a[1]) != ("etag" in b[1]):
        problems.append(f"etag rails {a[1].get('etag')} rust {b[1].get('etag')}")
    if normalize_allowed(a[0], a[2]) != normalize_allowed(b[0], b[2]):
        problems.append(f"body differs:\n      rails {a[2][:600]!r}\n      rust  {b[2][:600]!r}")
    return problems

L = "%5B%5D"
def ag_queries(aids):
    aid_csv = ",".join(aids[:2])
    return [
        "",
        "?include[]=assignments&per_page=50",
        f"?exclude_assignment_submission_types{L}=wiki_page&exclude_response_fields{L}=description"
        f"&exclude_response_fields{L}=in_closed_grading_period&exclude_response_fields{L}=needs_grading_count"
        f"&exclude_response_fields{L}=rubric&include{L}=assignment_group_id&include{L}=assignment_visibility"
        f"&include{L}=assignments&include{L}=grades_published&include{L}=post_manually&include{L}=checkpoints"
        f"&include{L}=has_rubric&include{L}=peer_review&override_assignment_dates=false&hide_zero_point_quizzes=true&per_page=50",
        f"?exclude_assignment_submission_types{L}=wiki_page&exclude_response_fields{L}=description"
        f"&exclude_response_fields{L}=rubric&include{L}=assignments&include{L}=all_dates&include{L}=module_ids"
        f"&override_assignment_dates=false&per_page=50",
        "?include[]=assignments&include[]=overrides&include[]=can_edit&override_assignment_dates=true&per_page=50",
        "?include[]=assignments&include[]=submission&include[]=score_statistics&per_page=50",
        "?include[]=assignments&include[]=submission&include[]=observed_users&per_page=50",
        "?per_page=1&page=1",
        "?per_page=1&page=2",
        f"?include[]=assignments&assignment_ids={aid_csv}" if aid_csv else "?include[]=assignments",
    ]

def asg_queries(aids):
    aid_q = "&".join(f"assignment_ids[]={a}" for a in aids[:2])
    return [
        "",
        "?per_page=50",
        "?per_page=3&page=1",
        "?per_page=3&page=2",
        "?include[]=all_dates&include[]=can_edit&exclude_checkpoints=true&per_page=50",
        "?include[]=overrides&include[]=assignment_visibility&override_assignment_dates=false&per_page=50",
        "?include[]=submission&include[]=score_statistics&per_page=50",
        "?include[]=submission&include[]=observed_users&per_page=50",
        "?post_to_sis=true&per_page=50",
        "?needs_grading_count_by_section=true&per_page=50",
        f"?{aid_q}" if aid_q else "?per_page=10",
    ]

reads = []
for c in world["courses"]:
    c = str(c)
    pool = sorted(set(enrolled.get(c, [])))
    viewers = R.sample(pool, min(4, len(pool))) + R.sample(admins, min(1, len(admins))) + [str(R.choice(world["users"]))]
    viewers = [v for v in dict.fromkeys(viewers) if v in logins] + [None]
    aids = asgs_by_course.get(c, [])
    gids = groups_by_course.get(c, [])
    for who in viewers:
        for q in ag_queries(aids):
            reads.append((who, f"/api/v1/courses/{c}/assignment_groups{q}", True))
        for q in asg_queries(aids):
            reads.append((who, f"/api/v1/courses/{c}/assignments{q}", True))
        if gids:
            reads.append((who, f"/api/v1/courses/{c}/assignment_groups/{gids[0]}/assignments?per_page=50", True))
    tok = next((v for v in viewers if v and v in world["tokens"]), None)
    if tok:
        reads.append((tok, f"/api/v1/courses/{c}/assignment_groups?include[]=assignments&per_page=50", False))
        reads.append((tok, f"/api/v1/courses/{c}/assignments?per_page=50", False))

for course in ["999999"] + [d[0] for d in deleted]:
    u = next(iter(logins))
    reads.append((u, f"/api/v1/courses/{course}/assignment_groups", True))
    reads.append((u, f"/api/v1/courses/{course}/assignments", True))

same = diffs = 0
for who, path, session in reads:
    string_ids = R.random() < 0.35
    a = send(rails, path, who, session, string_ids)
    b = send(rust, path, who, session, string_ids)
    problems = compare(a, b)
    if problems:
        diffs += 1
        if diffs <= 25:
            print(f"GET {who} {path} session={session} string_ids={string_ids}\n  " + "\n  ".join(problems))
    else:
        same += 1
print(f"reads: {same} same, {diffs} differ, {same + diffs} total")
sys.exit(1 if diffs else 0)
