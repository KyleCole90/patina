#!/usr/bin/env python3
"""W31 jobs-gates parity gate on the --internal network w31-jobs-gates-net (no outbound).
The world (world.rb) is seeded once. Each case restores it, enqueues its jobs with Rails
(cases/<case>.rb), and snapshots that state. Rails runs the production worker loop twice and
Rust drains once from the same snapshot; every public table, the Redis keys and the fakes'
state are compared. Columns that differ between the two Rails runs are reported and ignored.

usage: gate.py [case ...]   env: RUST_BIN, RESEED=1 (world), RECASE=1 (case snapshots)"""
from pathlib import Path
import json, os, re, shutil, subprocess, sys, time
W = os.path.dirname(os.path.realpath(__file__))
REPO = os.environ.get("GATE_REPO") or subprocess.check_output(
    ["git", "-C", W, "rev-parse", "--show-toplevel"], text=True).strip()
sys.path.insert(0, f"{REPO}/rust/scripts")
import gate_db
P = os.environ.get("GATE_PREFIX", "w32-jobs-tail-2")
gate_db.PG, gate_db.REDIS = f"{P}-pg", f"{P}-redis"
REDIS_DB = int(os.environ.get("GATE_SLOT", "9"))
DB, NET = f"canvas_test_{REDIS_DB}", f"{P}-net"
BIN = os.environ.get("RUST_BIN", f"/scratch/cargo/{P}/x86_64-unknown-linux-musl/gate/canvas-server")
NOW = "2026-06-15T12:00:00.000000Z"
FAKES = "198.18.249.10"

CASES = sorted(f[:-3] for f in os.listdir(f"{W}/cases") if f.endswith(".rb") and not f.startswith("_"))


def mounts(case):
    if case == "copy_instfs_folder":
        case = "copy_instfs"
    os.makedirs(f"{REPO}/config/locales/generated", exist_ok=True)
    m = ["-v", f"{REPO}:/usr/src/app",
         "-v", "canvas-lms_bundler:/home/docker/.bundle", "-v", "canvas-lms_canvas-docker-gems:/home/docker/.gem",
         "-v", "canvas-lms_locales:/usr/src/app/config/locales/generated",
         "-v", "/usr/src/app/log", "-v", f"{W}/tmp:/usr/src/app/tmp"]
    for f in sorted(os.listdir(f"{W}/configs")):
        # configs/<case>--<file> is mounted for that case only; configs/all--<file> always
        pre, _, name = f.partition("--")
        if pre in ("all", case):
            m += ["-v", f"{W}/configs/{f}:/usr/src/app/config/{name}:ro"]
    return m


ENV = ["-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1", "-e", f"PARALLEL_INDEX={REDIS_DB}",
       "-e", f"CANVAS_DATABASE_TEST={DB}", "-e", "POSTGRES_PASSWORD=sekret", "-e", "AWS_EC2_METADATA_DISABLED=true",
       "--env-file", f"{REPO}/rust/config/test-mode.env",
       # the gate CA (infra.sh) for the legacy Turnitin API's TLS fake
       "-v", f"{W}/tls/bundle.crt:/etc/w32-bundle.crt:ro", "-e", "SSL_CERT_FILE=/etc/w32-bundle.crt"]


def run_dir(name):
    d = f"{W}/runs/{name}"
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)
    return d


def rails(script, case=None, args=()):
    cmd = ["docker", "run", "--rm", "--network", NET, "--hostname", "w32-worker", *ENV, *mounts(case),
           "-v", f"{script}:/tmp/run.rb:ro", "-v", f"{W}:/gate:ro", "-w", "/usr/src/app", "canvas-lms-web",
           "bundle", "exec", "rails", "runner", "/tmp/run.rb", *args]
    r = subprocess.run(cmd, text=True, capture_output=True)
    out = "\n".join(l for l in r.stdout.splitlines() if l.startswith(("SEED_OK", "CASE_OK", "RAILS_RAN", "FAILED")))
    if r.returncode:
        raise SystemExit("rails failed:\n" + r.stdout[-1500:] + "\n".join(l for l in r.stderr.splitlines() if not l.lstrip().startswith("from ") or "/tmp/run.rb" in l or "/gate/" in l)[-3000:])
    return out


def rust(d, case=None):
    name = f"{P}-rust"
    subprocess.run(["docker", "rm", "-f", name], capture_output=True)
    subprocess.run(["docker", "run", "-d", "--rm", "--name", name, "--hostname", "w32-worker", "--network", NET, *ENV,
                    *mounts(case), "-v", f"{BIN}:/usr/local/bin/canvas-server:ro",
                    "-e", "CANVAS_TEST_SERVER_MODE=1", "-e", "CANVAS_UPSTREAM=http://127.0.0.1:9", "-e", "PORT=3000",
                    "-e", "CANVAS_REDIS_HOST=redis",
                    "-w", "/usr/src/app", "--entrypoint", "/usr/local/bin/canvas-server", "canvas-lms-web"],
                   check=True, capture_output=True)
    for _ in range(90):
        if subprocess.run(["docker", "exec", name, "curl", "-fs", "-m", "5", "-o", "/dev/null",
                           "http://localhost:3000/health_check"]).returncode == 0:
            break
        time.sleep(1)
    out = subprocess.run(["docker", "exec", name, "curl", "-sS", "-m", "300", "-X", "POST", "-H", "X-Canvas-Test-Reset: 1",
                          "-H", f"X-Canvas-Test-Now: {NOW}", "-H", "X-Canvas-Test-Time-Frozen: 1", "-H", "X-Canvas-Rust-Jobs-Only: 1",
                          "http://localhost:3000/rust_test/run_jobs"], text=True, capture_output=True).stdout
    logs = subprocess.run(["docker", "logs", name], text=True, capture_output=True)
    open(f"{d}/rust.log", "w").write(logs.stdout + logs.stderr)
    subprocess.run(["docker", "rm", "-f", name], capture_output=True)
    return out


def fake(port, path, body=None):
    if port == 80:  # the Turnitin fake has its own container
        return json.loads(subprocess.check_output(["docker", "exec", f"{P}-tii", "python3", "-c",
            "import urllib.request,sys;r=urllib.request.Request('http://127.0.0.1'+sys.argv[1],method=sys.argv[2],data=None if sys.argv[2]=='GET' else sys.argv[3].encode());print(urllib.request.urlopen(r).read().decode())",
            path, "GET" if body is None else "POST", json.dumps(body)], text=True))
    code = (f"import urllib.request,json;b={json.dumps(json.dumps(body)) if body is not None else 'None'};"
            f"r=urllib.request.Request('http://127.0.0.1:{port}{path}',method='GET' if b is None else 'POST',"
            f"data=None if b is None else b.encode());print(urllib.request.urlopen(r).read().decode())")
    return json.loads(subprocess.check_output(["docker", "exec", f"{P}-fakes", "python3", "-c", code], text=True))


UUIDRE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def fake_state():
    out = {}
    for port in (9002, 9003, 9004, 9006, 9007, 80):
        try:
            st = fake(port, "/_admin/state")
        except Exception:
            if port == 80:
                raise
            continue
        st = json.loads(UUIDRE.sub("UUID", re.sub(r"(token|X-Amz-[A-Za-z-]+)=[^&\"]*", r"\1=X", json.dumps(st, sort_keys=True))))
        # Turnitin retries are ordered. Other collectors use threads.
        for k, v in st.items():
            if port != 80 and isinstance(v, list):
                st[k] = sorted(v, key=lambda x: json.dumps(x, sort_keys=True))
        out[str(port)] = st
    return out


FAKE_SEEDS = {  # case: [(port, path, body)] applied after every reset
    "gc_null_root": [(9003, "/_admin/seed", {"uuid": f"cccccccc-0000-4000-8000-{n:012d}", "body_b64": "ZGF0YQ=="})
                      for n in (1, 4)],
    # legacy Turnitin API answers (fake_tii.py): update says 206, so the fixer creates
    "tii_legacy_assignment": [(80, "/_admin/seed", {"fid": "4", "rcodes": [206, 41]})],
    "tii_legacy_2305_broken": [(80, "/_admin/seed", {"fid": "4", "rcodes": [999]})],
    "copy_instfs": [(9003, "/_admin/seed", {"uuid": "cccccccc-0000-4000-8000-000000000001", "body_b64": "ZGF0YQ=="})],
    "copy_instfs_fail": [(9003, "/_admin/seed", {"uuid": "cccccccc-0000-4000-8000-000000000001", "body_b64": "ZGF0YQ=="}),
                         (9003, "/_admin/fail_uploads", {"n": 99})],
}


FAKE_SEEDS["copy_instfs_folder"] = FAKE_SEEDS["copy_instfs"]

def reset_fakes(case=None):
    for port in (9002, 9003, 9004, 9006, 9007, 80):
        try:
            fake(port, "/_admin/reset", {})
        except Exception:
            if port == 80:
                raise
    for port, path, body in FAKE_SEEDS.get(case, []):
        fake(port, path, body)


MAIL_VOLATILE = [(re.compile(r"^Date: .*$", re.M), "Date: <date>"),
                 (re.compile(r"^Message-ID: .*$", re.M | re.I), "Message-ID: <id>"),
                 (re.compile(r"--==_mimepart_[0-9a-f_]+"), "--<boundary>"),
                 (re.compile(r'boundary="?[^";\r\n]+"?'), 'boundary="<boundary>"'),
                 # SupportHelpers::Fixer error mail: "<msg><br/><br/><backtrace>", quoted-printable
                 (re.compile(r"=\r?\n"), ""),
                 (re.compile(r"(failed because .*?<br/><br/>).*", re.S), r"\1<backtrace>\n")]


def clear_mail():
    for name in os.listdir(f"{W}/mail"):
        os.remove(f"{W}/mail/{name}")


def collect_mail():
    time.sleep(0.5)
    out = []
    for name in sorted(os.listdir(f"{W}/mail"), key=lambda n: int(re.sub(r"\D", "", n) or 0)):
        data = open(f"{W}/mail/{name}", errors="replace").read()
        for pat, rep in MAIL_VOLATILE:
            data = pat.sub(rep, data)
        if "<backtrace>" in data:
            # Mail picks quoted-printable once a line passes 998 chars, so the
            # encoding follows the backtrace's length
            data = re.sub(r"^Content-Transfer-Encoding: .*$", "Content-Transfer-Encoding: <cte>", data, flags=re.M)
        out.append(data)
    return sorted(out)


def redis_keys():
    out = subprocess.run(["docker", "exec", f"{P}-redis", "redis-cli", "-n", str(REDIS_DB), "--scan"],
                         text=True, capture_output=True).stdout
    # the Rust test server's own requests (health check, run_jobs) are throttled by IP
    return sorted(k for k in out.split() if not k.startswith("request_throttling:"))


# Ruby backtrace line: "path:line:in 'label'" (3.4) or "path:line:in `label'" (<3.4)
FRAME = re.compile(r"^.+?(?::\d+)?:in [`'].+'$")


def trace_shape(text):
    msg, _, rest = text.partition("\\n")
    lines = [l for l in rest.split("\\n") if l]
    frames = [l for l in lines if l != "<Caused>"]
    caused = "+CAUSED" * (len(lines) - len(frames))
    shape = ("TRACE_OK" + caused) if frames and all(FRAME.match(f) for f in frames) else f"TRACE_BAD:{rest[:300]}"
    return f"{msg}|{shape}"


def norm(t):
    cols = {name: [c.strip() for c in t[name][0].split(",")] for name in t}
    out = dict(t)

    def fix(table, fn):
        if table not in t:
            return
        c, rows = t[table]
        out[table] = (c, sorted(fn(cols[table], r.split("\t")) for r in rows))

    def er(cs, v):
        i = {n: k for k, n in enumerate(cs)}
        v[i["backtrace"]] = trace_shape("x\\n" + v[i["backtrace"]]).split("|")[1]
        d = v[i["data"]]
        d = re.sub(r"pid: \d+", "pid: PID", d)
        d = re.sub(r"(worker_name: \S+?):\d+", r"\1:PID", d)
        v[i["data"]] = d
        return "\t".join(v)

    def fj(cs, v):
        i = {n: k for k, n in enumerate(cs)}
        v[i["last_error"]] = trace_shape(v[i["last_error"]])
        return "\t".join(v)

    fix("error_reports", er)
    fix("failed_jobs", fj)
    fix("delayed_jobs", fj)
    return out


SEQ_TABLES = ("error_reports", "failed_jobs", "delayed_jobs", "progresses", "messages", "stream_items",
              "stream_item_instances", "enrollments", "conversation_messages",
              "conversation_message_participants", "delayed_messages", "media_tracks", "attachments",
              "content_participation_counts", "versions", "auditor_feature_flag_records")


def reset_sequences():
    sql = "".join(
        f"SELECT setval(pg_get_serial_sequence('public.{t}', 'id'), coalesce((SELECT max(id) FROM public.{t}), 0) + 1, false) "
        ";\n" for t in SEQ_TABLES)
    r = subprocess.run(["docker", "exec", "-i", f"{P}-pg", "psql", "-U", "postgres", "-d", DB, "-qAt"],
                       input=sql, text=True, capture_output=True)
    if "ERROR" in r.stderr:
        print("reset_sequences:", r.stderr.strip()[:300])


def psql(sql):
    r = subprocess.run(["docker", "exec", "-i", f"{P}-pg", "psql", "-U", "postgres", "-d", DB, "-qAt", "-v", "ON_ERROR_STOP=1"],
                       input=sql, text=True, capture_output=True)
    if r.returncode:
        raise SystemExit("psql: " + r.stderr[-800:])
    return r.stdout


def inject(case):
    """cases/<case>.sql: fault injection (triggers) for that case; every other case runs without."""
    psql("DO $$ DECLARE r record; BEGIN FOR r IN SELECT tgname, tgrelid::regclass AS t FROM pg_trigger "
         "WHERE tgname LIKE 'w32_fail%' LOOP EXECUTE format('DROP TRIGGER %I ON %s', r.tgname, r.t); END LOOP; END $$;")
    path = f"{W}/cases/{case}.sql"
    if os.path.exists(path):
        psql(FAIL_FN + open(path).read())


# RAISE with the SQLSTATE given as the trigger's first argument.
FAIL_FN = """CREATE OR REPLACE FUNCTION w32_fail() RETURNS trigger LANGUAGE plpgsql AS $f$
BEGIN RAISE EXCEPTION 'w32 injected %', TG_ARGV[0] USING ERRCODE = TG_ARGV[0]; END $f$;
"""


def collect(d, label):
    snap = gate_db.snapshot(DB)
    open(f"{d}/db.sql", "w").write(snap)
    if os.path.isdir(f"{W}/tmp/files"):  # stored attachment bytes, for debugging diffs
        subprocess.run(["cp", "-r", f"{W}/tmp/files", f"{d}/files"], capture_output=True)
    ext = fake_state()
    keys = redis_keys()
    mail = collect_mail()
    json.dump({"fakes": ext, "redis": keys, "mail": mail}, open(f"{d}/{label}.json", "w"), indent=1, sort_keys=True)
    return {"fakes": ext, "redis": keys, "mail": mail, "tables": norm(gate_db.tables(snap))}


# Ruby's Dir.mktmpdir suffix varies in length. A one-character difference
# changes template size by four bytes and also changes ZIP compression.
# Check stored sizes and digests against the actual bytes before comparing
# every archive member with only the temporary path randomness removed.
def copy_payloads(case, d, tables):
    import base64, hashlib, io, zipfile

    template = case == "copy_template"
    if template:
        file = next(Path(d).glob("files/*/*/*/course_export.json"))
        files = [(file.name, "application/json", file.read_bytes())]
    else:
        files = [(name, ct, base64.b64decode(data)) for name, ct, data in fake(9003, "/_admin/bytes")]

    def stable(data):
        data = re.sub(rb"(/tmp/job-\d+-w32\.worker\.1-\d{8}-1-)[a-z0-9]{1,7}/", rb"\1RAND/", data)
        return re.sub(rb"/export_\d{1,4}(?=/|\")", b"/export_RAND", data) if template else data

    def digest(name, data):
        if data.startswith(b"PK"):
            with zipfile.ZipFile(io.BytesIO(data)) as archive:
                return sorted((item.filename, digest(item.filename, archive.read(item))) for item in archive.infolist())
        return hashlib.sha256(stable(data) if name.endswith(".json") else data).hexdigest()

    cols, rows = tables["attachments"]
    names = [c.strip() for c in cols.split(",")]
    for i, row in enumerate(rows):
        fields = row.split("\t")
        name = fields[names.index("filename")]
        if name == "notes.txt":
            continue
        data, = [data for path, _, data in files if Path(path).name == name]
        checksum = hashlib.md5(data) if template else hashlib.sha512(data)
        if fields[names.index("md5")] != checksum.hexdigest() or int(fields[names.index("size")]) != len(data):
            raise ValueError(f"{name} attachment size or digest differs from stored bytes")
        if name in ("overview.json", "course_export.json", "exported_data_cm_1.zip"):
            fields[names.index("size")] = str(len(stable(data))) if name.endswith(".json") else str(
                sum(len(stable(zip_entry)) for zip_entry in zip_entries(data)))
            rows[i] = "\t".join(fields)
    return [(stable(name.encode()).decode(), ct, digest(name, data)) for name, ct, data in files]


def zip_entries(data):
    import io, zipfile
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for item in archive.infolist():
            yield archive.read(item)


def diff_tables(t1, t2, tr):
    diffs = []
    for tbl in sorted(set(t1) | set(t2) | set(tr)):
        c1, r1 = t1.get(tbl, ("", [])); _, r2 = t2.get(tbl, ("", [])); _, rr = tr.get(tbl, ("", []))
        if r1 == rr:
            continue
        if len(r1) != len(rr) or len(r1) != len(r2):
            diffs.append(f"{tbl}: rows rails={len(r1)}/{len(r2)} rust={len(rr)}")
            continue
        cols = [c.strip() for c in c1.split(",")]
        nondet = {i for a, b in zip(r1, r2) for i, (x, y) in enumerate(zip(a.split("\t"), b.split("\t"))) if x != y}
        for idx, (a, r) in enumerate(zip(r1, rr)):
            for i, (x, y) in enumerate(zip(a.split("\t"), r.split("\t"))):
                if i not in nondet and x != y:
                    diffs.append(f"{tbl}[{idx}].{cols[i]}: rails={x[:400]!r} rust={y[:400]!r}")
        if nondet:
            diffs.append(f"  (note {tbl}: rails-nondeterministic cols ignored: {[cols[i] for i in sorted(nondet)]})")
    return diffs


def assignment_versions(tables):
    # Submission insert order varies between Rails runs. Compare assignment
    # YAML independently so that this cannot hide changes to its key order.
    cols, rows = tables["versions_0"]
    versions = {}
    for row in rows:
        fields = dict(zip(cols.split(", "), row.split("\t")))
        if fields["versionable_type"] == "Assignment":
            key = fields["versionable_id"], fields["number"]
            # Each imported assignment gets a fresh LTI context UUID.
            versions[key] = re.sub(r"(?<=\\nlti_context_id: )'?" + UUIDRE.pattern + "'?(?=\\\\n)",
                                   "UUID", fields["yaml"])
    return versions


def compare(r1, r2, rr):
    out = []
    if r1.get("uploads") != r2.get("uploads") or r1.get("uploads") != rr.get("uploads"):
        out.append("course copy upload paths, types or payloads differ")
    for key in ("fakes", "redis", "mail"):
        if r1[key] != r2[key]:
            out.append(f"  (note NONDETERMINISTIC rails {key})")
        elif r1[key] != rr[key]:
            out.append(f"{key} differs: rails={json.dumps(r1[key])[:1500]} rust={json.dumps(rr[key])[:1500]}")
    return out + diff_tables(r1["tables"], r2["tables"], rr["tables"])


def world():
    seed = f"{W}/world.sql"
    if not os.path.exists(seed) or os.environ.get("RESEED"):
        for path in Path(W, "runs").glob("*.sql"):
            path.unlink()
        gate_db.restore(DB, "", REDIS_DB)
        print(rails(f"{W}/partitions.rb"), flush=True)
        out = rails(f"{W}/world.rb")
        print(out, flush=True)
        open(f"{W}/world.json", "w").write(out.split("SEED_OK ", 1)[1].strip())
        open(seed, "w").write(gate_db.snapshot(DB))
    return open(seed).read()


def case_snapshot(case, base):
    path = f"{W}/runs/{case}.sql"
    if os.path.exists(path) and not os.environ.get("RECASE") and os.path.getmtime(path) > os.path.getmtime(f"{W}/cases/{case}.rb"):
        return open(path).read()
    gate_db.restore(DB, base, REDIS_DB)
    inject("")
    reset_fakes()
    print(f"[{case}] enqueue: {rails(f'{W}/cases/{case}.rb', case, ['/gate/world.json'])}", flush=True)
    snap = gate_db.snapshot(DB)
    open(path, "w").write(snap)
    return snap


def main():
    cases = sys.argv[1:] or CASES
    base = world()
    failed = 0
    for case in cases:
        snap = case_snapshot(case, base)
        res = {}
        for label in ("rails1", "rails2", "rust"):
            if label == "rust" and os.environ.get("RAILS_ONLY"):
                break
            if label == "rails2" and os.environ.get("ONE_RAILS"):
                res["rails2"] = res["rails1"]
                continue
            d = run_dir(f"{case}-{label}")
            gate_db.restore(DB, snap, REDIS_DB)
            inject(case)
            reset_sequences()
            reset_fakes(case)
            clear_mail()
            out = rails(f"{W}/run_rails.rb", case) if label != "rust" else rust(d, case)
            print(f"[{case}] {label}: {out.strip()[:600]}", flush=True)
            time.sleep(1)
            res[label] = collect(d, label)
            if case in ("copy_template", "copy_instfs", "copy_instfs_folder"):
                res[label]["uploads"] = copy_payloads(case, d, res[label]["tables"])
        if "rust" not in res:
            continue
        diffs = compare(res["rails1"], res["rails2"], res["rust"])
        if case == "cp32_bp_checkpoint":
            rails_yaml, rust_yaml = (assignment_versions(res[side]["tables"]) for side in ("rails1", "rust"))
            if not rails_yaml:
                raise ValueError("checkpoint sync produced no assignment versions")
            for key in sorted(rails_yaml.keys() | rust_yaml.keys()):
                if rails_yaml.get(key) != rust_yaml.get(key):
                    diffs.append(f"Assignment {key[0]} v{key[1]} YAML differs")
        real = [x for x in diffs if not x.startswith("  (note")]
        print(f"[{case}] {'PASS' if not real else 'FAIL'} tables={len(res['rust']['tables'])}", flush=True)
        for x in diffs[:60]:
            print("   ", x, flush=True)
        failed += bool(real)
    print(f"GATE {len(cases) - failed}/{len(cases)} PASS", flush=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
