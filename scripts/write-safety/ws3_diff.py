#!/usr/bin/env python3
"""Gate 1 for w17 write-safety3, run once per server on the same DB: course
pages whose shell writes (badge counts, asset accesses) and then either
answer or hand the request to Rails. Every row a request inserts or updates
(any table with `updated_at`, or a new `id`) is compared, normalized: ids,
timestamps and the per-run names dropped. A proxied page must leave exactly
the rows Rails alone leaves, so nothing is written twice.
Usage: ws3_diff.py [slot]"""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
from served import rust_served  # noqa: E402

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 1
RC = f"canvas-test-server-{SLOT}"
DB = f"canvas_test_{SLOT}"


def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()


SERVERS = {"rails": f"http://{ip(RC)}:3000", "rust": f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"}


class NR(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


O = urllib.request.build_opener(NR)


def runner(code):
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], text=True, stderr=subprocess.DEVNULL)
    return json.loads(out.strip().splitlines()[-1])


def psql(sql):
    return subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-At"],
                          input=sql, capture_output=True, text=True, check=True).stdout


TABLES = [l.split("|") for l in psql(
    "select c.table_name, bool_or(c.column_name = 'updated_at'), bool_or(c.column_name = 'id') "
    "from information_schema.columns c join information_schema.tables t using (table_schema, table_name) "
    "where c.table_schema = 'public' and t.table_type = 'BASE TABLE' and c.table_name not like 'pg_%' "
    "group by c.table_name").split()]
TABLES = [(t, u == "t", i == "t") for t, u, i in TABLES if u == "t" or i == "t"]
# rows every request writes on both servers alike, or bookkeeping of the harness itself
SKIP = {"schema_migrations", "ar_internal_metadata", "switchman_shards"}


def snapshot():
    parts = [f"select '{t}', coalesce(max(id), 0) from public.{t}" for t, _, i in TABLES if i and t not in SKIP]
    maxes = dict(l.split("|") for l in psql(" union all ".join(parts) + ";").split())
    now = psql("select clock_timestamp();").strip()
    return maxes, now


def changed(snap):
    maxes, t0 = snap
    out = []
    for t, has_u, has_i in TABLES:
        if t in SKIP:
            continue
        cond = []
        if has_i:
            cond.append(f"id > {maxes.get(t, 0)}")
        if has_u:
            cond.append(f"updated_at >= '{t0}'")
        rows = psql(f"select row_to_json(x) from public.{t} x where {' or '.join(cond)};")
        for r in rows.splitlines():
            out.append((t, norm(json.loads(r))))
    return sorted(out)


ID = re.compile(r"(^id$|_id$|_ids$|^uuid$|_at$|^created|^updated|^last_|token|^lock_version$|^asset_code$|^asset_string$|^context_code$|^ip_address$|^request_id$)")


def norm(row):
    out = {}
    for k, v in row.items():
        if ID.search(k):
            out[k] = None if v is None else "X"
        elif isinstance(v, str):
            out[k] = re.sub(r"\d{3,}", "N", v)
        else:
            out[k] = v
    return json.dumps(out, sort_keys=True)


def req(base, method, path, cookie=None, data=None, headers=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "text/html", "X-Canvas-Test-Reset": "1"}
    if cookie:
        h["Cookie"] = cookie
    h.update(headers or {})
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = O.open(r)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers, r.read().decode("utf-8", "replace")


def jar(old, headers):
    d = dict(x.split("=", 1) for x in old.split("; ")) if old else {}
    for c in headers.get_all("Set-Cookie") or []:
        k, v = c.split(";", 1)[0].split("=", 1)
        d[k] = v
    return "; ".join(f"{k}={v}" for k, v in d.items())


def login(uid):
    base = SERVERS["rails"]
    s, h, b = req(base, "GET", "/login/canvas")
    ck = jar("", h)
    f = {"pseudonym_session[unique_id]": uid, "pseudonym_session[password]": "asdfasdf1"}
    s, h, b = req(base, "POST", "/login/canvas", ck, urllib.parse.urlencode(f).encode(),
                  {"Content-Type": "application/x-www-form-urlencoded"})
    return jar(ck, h)


SETUP = r'''require "json"; Account.clear_special_account_cache!(force: true); Account.site_admin; Account.default
def user(n)
  u = User.create!(name: n); u.register!
  p = u.pseudonyms.create!(unique_id: "ws3_#{SecureRandom.hex(4)}@e.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
  [u, p.unique_id]
end
t, _ = user("Teacher"); s, suid = user("Student"); o, ouid = user("Outsider")
out = {suid: suid, ouid: ouid}
%w[plain cr].each do |k|
  c = Account.default.courses.create!(name: "WS3 #{k}", workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
  if k == "cr"
    c.conditional_release = true; c.save!
  end
  a = c.assignments.create!(title: "A", points_possible: 10, submission_types: "online_text_entry")
  m = c.context_modules.create!(name: "M"); m.add_item(type: "assignment", id: a.id)
  a.grade_student(s, grade: 5, grader: t)
  topic = c.discussion_topics.create!(title: "T", message: "m", user: t)
  # the badge count Rails' layout recomputes and saves
  ContentParticipationCount.where(context: c, user: s).delete_all
  q = c.quizzes.create!(title: "Q", description: "<p>$CANVAS_COURSE_REFERENCE$</p>"); q.publish!
  out[k] = c.id; out["#{k}_topic"] = topic.id; out["#{k}_quiz"] = q.id
end
puts JSON.generate(out)'''


CASES = [
    ("modules, served", "student", lambda s: f"/courses/{s['plain']}/modules"),
    ("modules, conditional release (proxied after the shell)", "student", lambda s: f"/courses/{s['cr']}/modules"),
    ("course home", "student", lambda s: f"/courses/{s['plain']}"),
    ("topic show", "student", lambda s: f"/courses/{s['plain']}/discussion_topics/{s['plain_topic']}"),
    # logs the asset access, then the quiz serializer hands the request to Rails
    ("quiz API show, proxied after the access log", "student", lambda s: f"/api/v1/courses/{s['plain']}/quizzes/{s['plain_quiz']}"),
    ("modules, logged out", None, lambda s: f"/courses/{s['plain']}/modules"),
    ("modules, unauthorized", "outsider", lambda s: f"/courses/{s['plain']}/modules"),
    ("course home, unauthorized", "outsider", lambda s: f"/courses/{s['plain']}"),
]

results = {}
for name, base in SERVERS.items():
    s = runner(SETUP)
    cookies = {"student": login(s["suid"]), "outsider": login(s["ouid"]), None: None}
    r = {}
    for label, who, path in CASES:
        snap = snapshot()
        st, h, b = req(base, "GET", path(s), cookies[who], headers={"Accept": "application/json"} if "/api/" in path(s) else None)
        rows = changed(snap)
        r[label] = {"status": st, "location": re.sub(r"\d+", "N", h.get("Location") or ""),
                    "rows": rows, "served": "rust" if rust_served(h) else "rails"}
    results[name] = r

diffs = 0
for k in results["rails"]:
    a, b = results["rails"][k], results["rust"][k]
    ok = {x: y for x, y in a.items() if x != "served"} == {x: y for x, y in b.items() if x != "served"}
    diffs += not ok
    tables = sorted({t for t, _ in a["rows"]})
    print(f"{'OK  ' if ok else 'DIFF'} {k}: status {a['status']}/{b['status']}, rust served by {b['served']}, rows {len(a['rows'])}/{len(b['rows'])} {tables}")
    if not ok:
        ra, rb = set(a["rows"]), set(b["rows"])
        for x in sorted(ra - rb):
            print("   rails only:", x)
        for x in sorted(rb - ra):
            print("   rust only: ", x)
print(f"\n{len(results['rails']) - diffs}/{len(results['rails'])} identical")
sys.exit(1 if diffs else 0)
