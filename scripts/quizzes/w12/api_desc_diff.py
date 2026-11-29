#!/usr/bin/env python3
"""Gate 1: quizzes_api create/update with HTML descriptions (process_incoming_html_content + sanitize)."""
import datetime, json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "12"))
HERE = os.path.dirname(os.path.abspath(__file__))
out = subprocess.run(["docker", "exec", "-i", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={SLOT + 1}",
                      "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", f"canvas-test-server-{SLOT}", "bash", "-c",
                      "cd /usr/src/app && bin/rails runner -"], input=open(os.path.join(HERE, "api_desc_setup.rb")).read(),
                     capture_output=True, text=True)
if "SEED" not in out.stdout:
    print(out.stdout[-2000:], out.stderr[:3000])
    sys.exit(2)
seed = json.loads(out.stdout.split("SEED", 1)[1].strip().splitlines()[0])
NOW = (datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=2)).strftime("%Y-%m-%dT%H:%M:%S.000000Z")
DESCS = [
    '<p>Read <b>this</b> &amp; <i>that</i></p><script>alert(1)</script>',
    '<p><a href="http://www.example.com/courses/1/pages/x">here</a> and <img src="http://other.example/a.png" onerror="x()"></p>',
    '<div style="color: red; position: fixed">styled</div><iframe src="https://www.youtube.com/embed/x"></iframe>',
    # a same-host file link: domain removed, and the attachment associated
    '<p><a href="http://www.example.com/courses/{course}/files/{file}/download">Link</a></p>',
]


def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", f"canvas_test_{SLOT}", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()


def send(base, method, path, ps, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Now": NOW, "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Pseudonym": str(ps)}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=json.dumps(body).encode(), method=method, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode(errors="replace")
    try:
        j = json.loads(b)
        return r.status, j.get("description") if isinstance(j, dict) else j, j.get("id") if isinstance(j, dict) else None
    except ValueError:
        return r.status, b[:200], None


ok = total = 0
for i, d in enumerate(DESCS):
    for name, method, path in (("create", "POST", "/api/v1/courses/{course}/quizzes"), ("update", "PUT", "/api/v1/courses/{course}/quizzes/{quiz}")):
        total += 1
        res = []
        for base, side in ((RAILS, "rails"), (RUST, "rust")):
            s = seed[side]
            st, desc, qid = send(base, method, path.format(**s), s["teacher"], {"quiz": {"title": f"D{i}", "description": d.format(**s)}})
            db = psql(f"select description from quizzes where id={qid or s['quiz']}")
            assoc = psql(f"select attachment_id = {s['file']}, context_concern, user_id is not null from attachment_associations "
                         f"where context_type='Quizzes::Quiz' and context_id={qid or s['quiz']} order by id")
            desc = re.sub(r"\d{3,}", "N", re.sub(r"verifier=[^&\"]+", "verifier=V", str(desc)))
            db = re.sub(r"\d{3,}", "N", db)
            # a fallback after the write would make Rails create a second quiz
            n = psql(f"select count(*) from quizzes where context_id={s['course']}")
            res.append((st, desc, db, n, assoc))
        if res[0] == res[1]:
            ok += 1
            print("OK  ", name, i, res[0])
        else:
            print("DIFF", name, i, "\n  rails", res[0], "\n  rust ", res[1])
print(f"\n{ok}/{total} identical")
sys.exit(0 if ok == total else 1)
