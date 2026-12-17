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


remote_pg = os.environ.get("SHARD_POSTGRES")
login_pg = gate_db.PG
enrollment_gate = os.environ.get("SHARD_ENROLLMENTS")
if enrollment_gate:
    assert remote_pg == f"w28-postgres-{slot}"
    path = f"courses/{base + more['course']}/enrollments"
    invitation = enrollment_gate in ("accept", "reject")
    state = "invited" if invitation else "active"
    create = path + f"?enrollment[user_id]={seed['s1']}&enrollment[enrollment_state]={state}"
    cases = [(actor, create, "POST") for actor in (None, "admin", "sub_admin", "sub_admin")]
    enrollment = f"{path}/{base + 1}"
    if invitation:
        task = "conclude" if enrollment_gate == "accept" else "delete"
        cases.append(("s1", f"{enrollment}/{enrollment_gate}", "POST"))
        cases.append(("sub_admin", f"{enrollment}?task={task}", "DELETE"))
    else:
        cases.append(("sub_admin", f"{enrollment}?task=deactivate", "DELETE"))
        cases.append(("sub_admin", f"{enrollment}/reactivate", "PUT"))
elif remote_pg:
    assert remote_pg == f"w28-postgres-{slot}"
    for actor in (None, "admin", "sub_admin"):
        cases.extend([
            (actor, f"courses/{base + more['course']}/users/{seed['s1']}/last_attended?date=2026-12-05", "PUT"),
            (actor, f"accounts/{base + more['sub']}?account%5Bname%5D=Changed", "PUT"),
            (actor, f"accounts/{remote}/sub_accounts?account%5Bname%5D=NewCampus", "POST"),
        ])


def remote_snapshot():
    if remote_pg:
        gate_db.PG = remote_pg
        try:
            return gate_db.snapshot(db)
        finally:
            gate_db.PG = login_pg
    return subprocess.check_output([
        "docker", "exec", gate_db.PG, "pg_dump", "-U", "postgres", "-d", db,
        "--schema=canvas_test_shard_1", "--data-only"], text=True, stderr=subprocess.DEVNULL)


def snapshot():
    remote_dump = remote_snapshot().replace("COPY canvas_test_shard_1.", "COPY public.")
    rows = gate_db.tables(remote_dump)
    if remote_pg:
        if enrollment_gate and "enrollments" in rows:
            columns, enrollments = rows["enrollments"]
            for i, row in enumerate(enrollments):
                fields = row.split("\t")
                uuid = columns.split(", ").index("uuid")
                assert len(fields[uuid]) == 40
                fields[uuid] = "<uuid>"
                enrollments[i] = "\t".join(fields)
        columns, accounts = rows["accounts"]
        uuid = columns.split(", ").index("uuid")
        for index, row in enumerate(accounts):
            fields = row.split("\t")
            if fields[columns.split(", ").index("name")] == "NewCampus":
                assert len(fields[uuid]) == 40
                accounts[index] = row.replace(fields[uuid], "<uuid>")
    return gate_db.tables(gate_db.snapshot(db)) | {"remote_" + k: v for k, v in rows.items()}


def send(server, actor, path, method="GET"):
    headers = {"Host": "www.example.com", "Accept": "application/json",
               "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Domain-Root-Account": str(seed["root"]),
               "X-Canvas-Test-Time-Frozen": "1", "X-Canvas-Test-Now": "2026-12-12T12:00:00Z"}
    if actor:
        headers["X-Canvas-Test-Pseudonym"] = str(seed[actor + "_p"])
    try:
        r = urllib.request.urlopen(urllib.request.Request(server + "/api/v1/" + path, headers=headers, method=method), timeout=60)
    except urllib.error.HTTPError as error:
        r = error
    body = r.read()
    try:
        body = json.loads(body)
        if not enrollment_gate and method == "POST" and r.status == 200:
            assert len(body["uuid"]) == 40
            body["uuid"] = "<uuid>"
    except ValueError:
        pass
    return (r.status, {k: r.headers.get(k) for k in ("Content-Type", "Cache-Control", "Pragma", "Location", "Link")}, body), r.headers


initial = gate_db.snapshot(db)
remote_initial = remote_snapshot() if remote_pg else None
before = snapshot()
if enrollment_gate:
    shadow = Path(__file__).resolve().parents[1] / "w28-gaps-shard/shadow.rb"
    subprocess.run(["docker", "exec", "-i", "-e", "DISABLE_SPRING=1", f"w28-rails-{slot}",
                    "bin/rails", "runner", "-"], input=shadow.read_bytes(), check=True)
rails = [send(sys.argv[3], *case)[0] for case in cases]
after = snapshot()
if remote_pg:
    assert rails[-1][0] == 200 and rails[-1][2]["id"] // 10**13 == seed["shard1"]
    if enrollment_gate:
        assert [r[0] for r in rails] == [401, 403, 200, 200, 200, 200], rails
        assert before["remote_users"] != after["remote_users"]
        assert "remote_enrollments" not in before and "remote_enrollments" in after
    else:
        assert before["remote_accounts"] != after["remote_accounts"]
    gate_db.PG = remote_pg
    try:
        gate_db.restore(db, remote_initial)
    finally:
        gate_db.PG = login_pg
else:
    for table in before.keys() | after.keys():
        if table.startswith("remote_") and before.get(table) != after.get(table):
            raise AssertionError(f"Rails changed remote table {table}")
gate_db.restore(db, initial, str(slot + 1))
failed = 0
for case, expected in zip(cases, rails):
    actual, headers = send(sys.argv[4], *case)
    if enrollment_gate and expected[0] in (401, 403):
        assert snapshot() == before, "Unauthorized enrollment changed database rows"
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
