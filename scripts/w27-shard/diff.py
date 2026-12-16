"""Run on the two-shard fixture. Compare HTTP, serving process and both schemas."""
import json
import os
from pathlib import Path
import subprocess
import sys
import urllib.error
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import gate_db
from served import served_by

seed, more = (json.loads(Path(p).read_text()) for p in sys.argv[1:3])
db = os.environ["CANVAS_DATABASE_TEST"]
slot = int(db.removeprefix("canvas_test_"))
assert db == f"canvas_test_{slot}" and slot != 8
base = seed["shard1"] * 10**13
remote = base + seed["s1_account"]
cases = [
    ("admin", f"accounts/{seed['root']}"),
    ("admin", f"accounts/{seed['base'] + seed['root']}"),
    ("admin", f"accounts/{seed['shard1']}~{seed['s1_account']}"),
    ("admin", f"accounts/{remote + 900000}"),
    ("admin", f"accounts/{remote + 10**13}"),
    ("sub_admin", f"accounts/{remote}?includes[]=global_id&includes[]=course_count&includes[]=sub_account_count"),
    ("sub_admin", f"accounts/{base + more['sub']}"),
    ("admin", f"accounts/{seed['root']}?unused={remote}"),
]
for actor in ("admin", "sub_admin", "teacher", None):
    for suffix in ("", "/settings", "/sub_accounts", "/courses", "/roles", "/permissions?permissions[]=read"):
        cases.append((actor, f"accounts/{remote}{suffix}"))
    cases.append((actor, f"courses/{base + more['course']}"))


def snapshot():
    remote_dump = subprocess.check_output([
        "docker", "exec", gate_db.PG, "pg_dump", "-U", "postgres", "-d", db,
        "--schema=canvas_test_shard_1", "--data-only"], text=True, stderr=subprocess.DEVNULL)
    return gate_db.tables(gate_db.snapshot(db) + remote_dump.replace("COPY canvas_test_shard_1.", "COPY public.remote_"))


def send(server, actor, path):
    headers = {"Host": "www.example.com", "Accept": "application/json",
               "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Domain-Root-Account": str(seed["root"]),
               "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Now": "2026-12-12T12:00:00Z"}
    if actor:
        headers["X-Canvas-Test-Pseudonym"] = str(seed[actor + "_p"])
    try:
        r = urllib.request.urlopen(urllib.request.Request(server + "/api/v1/" + path, headers=headers), timeout=60)
    except urllib.error.HTTPError as error:
        r = error
    body = r.read()
    try:
        body = json.loads(body)
    except ValueError:
        pass
    return (r.status, {k: r.headers.get(k) for k in ("Content-Type", "Cache-Control", "Pragma", "Location", "Link")}, body), r.headers


initial = gate_db.snapshot(db)
before = snapshot()
rails = [send(sys.argv[3], *case)[0] for case in cases]
after = snapshot()
# The course access row lives on the login shard. The remote schema
# must stay unchanged and is never restored between the two servers.
for table in before.keys() | after.keys():
    if table.startswith("remote_") and before.get(table) != after.get(table):
        raise AssertionError(f"Rails changed remote table {table}")
gate_db.restore(db, initial, str(slot + 1))
failed = 0
for case, expected in zip(cases, rails):
    actual, headers = send(sys.argv[4], *case)
    server = served_by(headers)
    ok = expected == actual and server == "rust"
    print("PASS" if ok else "FAIL", *case, expected[0], actual[0], server)
    if not ok:
        failed += 1
        print("rails", str(expected)[:1400], "\nrust ", str(actual)[:1400])
end = snapshot()
for table in before.keys() | after.keys() | end.keys():
    if after.get(table) != end.get(table):
        print("DB changed", table, str(after.get(table))[:500], str(end.get(table))[:500])
        failed += 1
print(len(cases), "requests,", failed, "failures")
sys.exit(bool(failed))
