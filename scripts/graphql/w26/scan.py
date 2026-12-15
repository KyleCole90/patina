"""Check the standalone assignment scan after sharing it with the topic callback."""
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
from urllib.error import HTTPError
from urllib.request import Request, urlopen

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import gate_db
from served import rust_served

slot = os.environ["SLOT"]
db = f"canvas_test_{slot}"
root = Path(os.environ["GQLB_DIR"])
seed = json.loads((root / f"gx_{slot}.json").read_text())
snapshot = (root / f"seed_{slot}.sql").read_text()
sql = runpy.run_path("topics.py", init_globals={"S": seed})["scan"].replace("now()", "'2026-05-04 12:00:00'")
path = f"/api/v1/courses/{seed['course']}/assignments/{seed['g1_asg']}/accessibility/queue_scan"


def request(server, pid):
    gate_db.restore(db, snapshot, str(int(slot) + 1))
    subprocess.run(["docker", "exec", "-i", gate_db.PG, "psql", "-q", "-U", "postgres",
                    "-d", db, "-v", "ON_ERROR_STOP=1"], input=sql, text=True, check=True)
    ip = subprocess.check_output(["docker", "inspect", "-f",
        "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}", server], text=True).split()[0]
    headers = {"Host": "www.example.com", "Accept": "application/json", "Content-Type": "application/json",
               "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
               "X-Canvas-Test-Now": "2026-05-04T12:00:00.000000Z", "X-Canvas-Test-Time-Frozen": "1"}
    if pid:
        headers["X-Canvas-Test-Pseudonym"] = str(pid)
    try:
        response = urlopen(Request(f"http://{ip}:3000{path}", data=b"{}", headers=headers), timeout=120)
    except HTTPError as error:
        response = error
    if "rust" in server:
        assert rust_served(response.headers)
    return response.status, response.headers["Content-Type"], json.loads(response.read()), gate_db.tables(gate_db.snapshot(db))


for role in ("teacher", "outsider", "signed_out"):
    left, right = (request(f"canvas-{kind}test-server-{slot}", seed.get(role + "_pid")) for kind in ("", "rust-"))
    assert left[:3] == right[:3], (role, left[:3], right[:3])
    assert left[3] == right[3], (role, [k for k in left[3].keys() | right[3].keys() if left[3].get(k) != right[3].get(k)])
    print(role, left[0], "HTTP and DB identical")
gate_db.restore(db, snapshot, str(int(slot) + 1))
