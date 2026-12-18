#!/usr/bin/env python3
"""Gate 1: Rails vs Rust parity for Services::SubmitHomeworkService::{CopyWorker,SubmitWorker}."""
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(SCRIPT_DIR))
import gate_db

DB = sys.argv[1]
REDIS_DB = int(sys.argv[2])
RAILS_CTR = sys.argv[3]
RUST_URL = sys.argv[4]
FILES_DIR = sys.argv[5]
MAIL_DIR = sys.argv[6]

FROZEN_ISO = "2026-12-17T12:00:00.000000Z"

CASES = [
    "copy_success",
    "copy_redirect",
    "copy_overwrite_dup",
    "copy_rename_dup",
    "copy_over_quota",
    "copy_404",
    "copy_too_many_redirects",
    "copy_malformed_url",
    "copy_relative_url",
    "copy_ssrf_blocked",
    "submit_success",
    "submit_failure",
    "submit_failure_no_email",
]

TS_PREFIX_RE = re.compile(r"^\d+_\d+__")


def psql_clean():
    gate_db.restore(DB, "", REDIS_DB)


def clear_files():
    if os.path.isdir(FILES_DIR):
        for entry in os.listdir(FILES_DIR):
            p = os.path.join(FILES_DIR, entry)
            if os.path.isdir(p):
                shutil.rmtree(p, ignore_errors=True)
            else:
                try:
                    os.unlink(p)
                except OSError:
                    pass


def snapshot_files():
    out = {}
    if not os.path.isdir(FILES_DIR):
        return out
    for root, _, names in os.walk(FILES_DIR):
        for n in names:
            full = os.path.join(root, n)
            rel = os.path.relpath(full, FILES_DIR)
            with open(full, "rb") as f:
                out[rel] = f.read()
    return out


def restore_files(snap):
    clear_files()
    for rel, data in snap.items():
        full = os.path.join(FILES_DIR, rel)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "wb") as f:
            f.write(data)


def normalized_files(files_map):
    out = {}
    for rel, data in files_map.items():
        parts = rel.split(os.sep)
        parts[-1] = TS_PREFIX_RE.sub("<TS>_<RAND>__", parts[-1])
        out["/".join(parts)] = data
    return out


def seed_case(case_name):
    psql_clean()
    clear_files()
    seed_rb = open(os.path.join(SCRIPT_DIR, "seed.rb")).read()
    proc = subprocess.run(
        [
            "docker", "exec", "-i", "-e", "DISABLE_SPRING=1", RAILS_CTR,
            "bundle", "exec", "rails", "runner", "-", case_name,
        ],
        input=seed_rb,
        text=True,
        capture_output=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"seed {case_name} failed:\n{proc.stdout}\n{proc.stderr}")
    for line in reversed(proc.stdout.splitlines()):
        if line.startswith("{"):
            return json.loads(line)
    raise RuntimeError(f"seed {case_name} produced no JSON:\n{proc.stdout}\n{proc.stderr}")


def clear_mail():
    for name in os.listdir(MAIL_DIR):
        os.remove(os.path.join(MAIL_DIR, name))


MAIL_VOLATILE = [
    (re.compile(rb"^Date: .*$", re.M), b"Date: <date>"),
    (re.compile(rb"^Message-ID: .*$", re.M | re.I), b"Message-ID: <id>"),
    (re.compile(rb"--==_mimepart_[0-9a-f_]+"), b"--<boundary>"),
    (re.compile(rb'boundary="?[^";\r\n]+"?'), b'boundary="<boundary>"'),
]


def collect_mail():
    """The SMTP fake's messages, in send order, minus random headers."""
    time.sleep(0.5)
    out = []
    for name in sorted(os.listdir(MAIL_DIR)):
        data = open(os.path.join(MAIL_DIR, name), "rb").read()
        for pat, rep in MAIL_VOLATILE:
            data = pat.sub(rep, data)
        out.append(data)
    return out


def run_rails_job(_job_id):
    rb = f"""
# The production worker loop (Delayed::Worker#run): configure_for_job sets
# Delayed::Worker.current_job, which Canvas::Errors.capture reads.
Timecop.freeze(Time.iso8601("{FROZEN_ISO}")) do
  worker = Delayed::Worker.new
  while (job = Delayed::Job.get_and_lock_next_available("spec run_jobs", Delayed::Settings.queue, 0, Delayed::MAX_PRIORITY))
    worker.send(:configure_for_job, job) {{ worker.perform(job) }}
  end
end
"""
    proc = subprocess.run(
        [
            "docker", "exec", "-i", "-e", "DISABLE_SPRING=1", RAILS_CTR,
            "bundle", "exec", "rails", "runner", "-",
        ],
        input=rb,
        text=True,
        capture_output=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"rails run_job {_job_id} failed:\n{proc.stdout}\n{proc.stderr}")


def run_rust_jobs():
    req = urllib.request.Request(
        f"{RUST_URL}/rust_test/run_jobs",
        data=b"",
        method="POST",
        headers={
            "X-Canvas-Test-Reset": "1",
            "X-Canvas-Test-Now": FROZEN_ISO,
            "X-Canvas-Test-Time-Frozen": "1",
        },
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        body = resp.read().decode()
        if resp.status != 200:
            raise RuntimeError(f"rust run_jobs {resp.status}: {body}")
        return json.loads(body)


def normalize_table(table, cols_str, rows):
    cols = [c.strip() for c in cols_str.split(",")]
    norm_rows = []
    for line in rows:
        vals = line.split("\t")
        row = dict(zip(cols, vals))
        if table == "attachments":
            if row.get("filename") and row["filename"] != r"\N":
                row["filename"] = TS_PREFIX_RE.sub("<TS>_<RAND>__", row["filename"])
            # Normalize timestamps to second precision where seed vs run_job ran at same frozen time
            for k in ("created_at", "updated_at", "modified_at"):
                if row.get(k) and row[k] != r"\N":
                    row[k] = row[k].split(".")[0]
        elif table == "thumbnails":
            row["id"] = "<ID>"
            row["uuid"] = "<UUID>"
            if row.get("filename") and row["filename"] != r"\N":
                row["filename"] = TS_PREFIX_RE.sub("<TS>_<RAND>__", row["filename"])
            for k in ("created_at", "updated_at"):
                if row.get(k) and row[k] != r"\N":
                    row[k] = row[k].split(".")[0]
        elif table == "progresses":
            for k in ("created_at", "updated_at"):
                if row.get(k) and row[k] != r"\N":
                    row[k] = row[k].split(".")[0]
        elif table == "error_reports":
            # inst-jobs' before(:error) report (BackgroundJob context) is
            # compared too; only the worker's host and pid vary.
            row["id"] = "<ID>"
            row["backtrace"] = "<BACKTRACE>"
            if "process_type: BackgroundJob" in row.get("data", ""):
                row["data"] = re.sub(r"(hostname|pid|session_id): [^\\\n]*", r"\1: <X>", row["data"])
                row["data"] = re.sub(r"(worker_name: )[^\\\n]*", r"\1<X>", row["data"])
            elif row.get("category") == "Services::SubmitHomeworkService::EmailWorker":
                row["data"] = re.sub(r"(hostname|pid|session_id): [^\\\n]*", r"\1: <X>", row["data"])
            else:
                row["data"] = "<DATA>"
            for k in ("created_at", "updated_at"):
                if row.get(k) and row[k] != r"\N":
                    row[k] = row[k].split(".")[0]
            # Normalize message for unexpected errors where Ruby exception class text differs
            if row.get("category") == "attachment_clone_url":
                row["message"] = "<CLONE_ERR_MSG>"
        elif table in ("delayed_jobs", "failed_jobs"):
            row["id"] = "<ID>"
            for k in ("created_at", "updated_at", "run_at", "failed_at"):
                if row.get(k) and row[k] != r"\N":
                    row[k] = row[k].split(".")[0]
            # Normalize YAML whitespace differences in handler (e.g. quotes / line wrapping)
            if row.get("handler"):
                row["handler"] = re.sub(r"\s+", " ", row["handler"]).strip()
            if row.get("last_error"):
                # Ruby appends its backtrace after the message
                row["last_error"] = row["last_error"].split("\\n")[0]
        elif table.startswith("versions"):
            row["id"] = "<ID>"
            for k in ("created_at", "updated_at"):
                if row.get(k) and row[k] != r"\N":
                    row[k] = row[k].split(".")[0]
            if row.get("yaml"):
                row["yaml"] = re.sub(r"lti_id: [0-9a-f-]{36}", "lti_id: <UUID>", row["yaml"])
        elif table in ("courses", "users", "assignments", "submissions", "submission_comments", "attachment_upload_statuses", "context_module_progressions"):
            for k in ("created_at", "updated_at", "submitted_at"):
                if row.get(k) and row[k] != r"\N":
                    row[k] = row[k].split(".")[0]
            if table == "submission_comments":
                row["id"] = "<ID>"
            if table == "attachment_upload_statuses":
                row["id"] = "<ID>"
            if table == "submissions":
                row["id"] = "<ID>"
                if row.get("lti_id") and row["lti_id"] != r"\N":
                    row["lti_id"] = "<UUID>"
        norm_rows.append(tuple((c, row[c]) for c in cols))
    norm_rows.sort()
    return norm_rows


def diff_case(case_name, rails_snap, rust_snap, rails_files, rust_files):
    rt = gate_db.tables(rails_snap)
    ut = gate_db.tables(rust_snap)
    diffs = []
    all_tables = sorted(set(rt.keys()) | set(ut.keys()))
    for tbl in all_tables:
        r_cols, r_rows = rt.get(tbl, ("", []))
        u_cols, u_rows = ut.get(tbl, ("", []))
        if tbl not in rt:
            diffs.append(f"  table {tbl}: only in Rust ({len(u_rows)} rows)")
            continue
        if tbl not in ut:
            diffs.append(f"  table {tbl}: only in Rails ({len(r_rows)} rows)")
            continue
        rn = normalize_table(tbl, r_cols, r_rows)
        un = normalize_table(tbl, u_cols, u_rows)
        if rn != un:
            diffs.append(f"  table {tbl} differs:")
            for i in range(max(len(rn), len(un))):
                rv = dict(rn[i]) if i < len(rn) else None
                uv = dict(un[i]) if i < len(un) else None
                if rv != uv:
                    if rv and uv:
                        for k in rv:
                            if rv[k] != uv.get(k):
                                diffs.append(f"    row[{i}].{k}: rails={rv[k]!r} rust={uv.get(k)!r}")
                    else:
                        diffs.append(f"    row[{i}]: rails={rv!r} rust={uv!r}")
    rf = normalized_files(rails_files)
    uf = normalized_files(rust_files)
    if rf != uf:
        diffs.append(f"  files differ: rails={list(rf.keys())} rust={list(uf.keys())}")
        for k in sorted(set(rf.keys()) | set(uf.keys())):
            if rf.get(k) != uf.get(k):
                diffs.append(f"    file {k}: rails_len={len(rf.get(k, b''))} rust_len={len(uf.get(k, b''))}")
    return diffs


def main():
    passed = 0
    failed = 0
    for case in CASES:
        meta = seed_case(case)
        snap = gate_db.snapshot(DB)
        f_snap = snapshot_files()
        clear_mail()

        # Run Rails
        run_rails_job(meta["job_id"])
        rails_snap = gate_db.snapshot(DB)
        rails_files = snapshot_files()
        rails_mail = collect_mail()
        clear_mail()

        # Restore identical DB + files + Redis
        gate_db.restore(DB, snap, REDIS_DB)
        restore_files(f_snap)

        # Run Rust
        res = run_rust_jobs()
        rust_snap = gate_db.snapshot(DB)
        rust_files = snapshot_files()
        rust_mail = collect_mail()

        diffs = diff_case(case, rails_snap, rust_snap, rails_files, rust_files)
        if rails_mail != rust_mail:
            diffs.append(f"  mail differs: rails={len(rails_mail)} rust={len(rust_mail)}")
            for i, (r, u) in enumerate(zip(rails_mail, rust_mail)):
                if r != u:
                    diffs.append(f"    mail[{i}] rails:\n{r.decode(errors='replace')}\n    rust:\n{u.decode(errors='replace')}")
            for extra in rails_mail[len(rust_mail):] + rust_mail[len(rails_mail):]:
                diffs.append(f"    unmatched:\n{extra.decode(errors='replace')}")
        elif rails_mail:
            print(f"  {case}: {len(rails_mail)} identical email(s)")
        reports = [r for r in gate_db.tables(rails_snap).get("error_reports", ("", []))[1]]
        jobs = sum("process_type: BackgroundJob" in r for r in reports)
        if not diffs and res.get("ran", 0) >= 1:
            print(f"PASS {case} (ran={res.get('ran')}, error_reports={len(reports)}, BackgroundJob={jobs})")
            passed += 1
        else:
            print(f"FAIL {case} (ran={res.get('ran')})")
            for d in diffs:
                print(d)
            failed += 1
    print(f"\nGate 1 summary: {passed}/{len(CASES)} identical, {failed} failed")
    sys.exit(0 if failed == 0 else 1)


if __name__ == "__main__":
    main()
